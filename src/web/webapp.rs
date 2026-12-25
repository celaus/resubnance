use std::error::Error;
use std::sync::LazyLock;
use std::{
    collections::BTreeMap,
    env,
    fs,
    io,
    path::PathBuf,
};

use crate::web::WebAppState;
use crate::{
    config::{
        self,
    },
    svc::{
        ServiceFactory,
        tracks::{
            MUSIC_FORMAT_EXT,
            TracklistSourceProvider,
            subsonic::SubsonicMusicSourceFactory,
        },
    },
};
use axum::extract::{
    Path,
    State,
};
use axum::response::{
    Html,
    IntoResponse,
    Response,
};
use http::StatusCode;
use serde::{
    Deserialize,
    Serialize,
};
use tera::{
    Context,
    Tera,
};

use tera_contrib::{
    filesize_format,
    format,
};

static TEMPLATES: LazyLock<Tera> = LazyLock::new(|| {
    let location = "templates/*";
    let mut tera = tera::Tera::default();
    tera.register_filter("format", format::format);
    tera.register_filter("filesize_format", filesize_format::filesize_format);
    // tera.autoescape_on(vec![".html", ".sql"]);
    tera.autoescape_on(Vec::<&str>::default());

    tera.load_from_glob(location).unwrap();
    tera
});

pub async fn webapp(State(state): State<WebAppState>) -> Response {
    let config = state.config;
    let mut context = Context::new();
    context.insert("name", &config.server.name);
    context.insert("baseUrl", &config.server.external_url);
    context.insert("version", &format!("v{}", env!("CARGO_PKG_VERSION")));
    match TEMPLATES.render("index.html", &context) {
        Ok(t) => Html(t).into_response(),
        Err(e) => internal_server_error(e),
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Params {
    id: String,
}

pub async fn cache_delete_by_id(
    Path(params): Path<Params>,
    State(state): State<WebAppState>,
) -> Response {
    let cache_dir = state.cache_dir_or_env_tempdir();
    let id = params.id;
    tracing::debug!(id_to_delete = id, "deleting cached file with id");
    match tokio::task::block_in_place(move || find_all_cached_files(cache_dir)) {
        Ok(all_cached_mp3s) => {
            let to_delete = all_cached_mp3s
                .into_iter()
                .filter_map(
                    |m| match m.file_stem().map(|f| f.to_string_lossy().to_string()) {
                        Some(name) if name == id => Some(m),
                        _ => None,
                    },
                )
                .next();
            if let Some(f) = to_delete {
                match tokio::fs::remove_file(&f).await {
                    Ok(_) => (StatusCode::OK, "").into_response(),
                    Err(e) => internal_server_error(e),
                }
            } else {
                (StatusCode::NOT_FOUND, "Not Found").into_response()
            }
        }
        Err(e) => internal_server_error(e),
    }
}

pub async fn cache_delete_all(State(state): State<WebAppState>) -> Response {
    let cache_dir = state.cache_dir_or_env_tempdir();
    match tokio::task::block_in_place(move || find_all_cached_files(cache_dir)) {
        Ok(all_cached_mp3s) => {
            for mp3 in all_cached_mp3s {
                if let Err(e) = tokio::fs::remove_file(mp3.as_path()).await {
                    tracing::warn!(
                        mp3 = mp3.to_str().unwrap(),
                        action = "delete",
                        msg = "Cannot delete file"
                    );
                    return internal_server_error(e);
                }
            }
            (StatusCode::OK, "").into_response()
        }
        Err(e) => internal_server_error(e),
    }
}

pub async fn cache(State(state): State<WebAppState>) -> Response {
    let cache_dir = state.cache_dir_or_env_tempdir();
    let config = state.config;

    match build_cached_items(cache_dir.clone(), config.subsonic.clone()).await {
        Ok(cached_items) => {
            let mut context = Context::new();
            context.insert("name", &config.server.name);
            context.insert("baseUrl", &config.server.external_url);
            context.insert("version", &format!("v{}", env!("CARGO_PKG_VERSION")));
            context.insert("cache", &cached_items);
            context.insert("cache_dir", &cache_dir.to_string_lossy().to_string());

            match TEMPLATES.render("cache.html", &context) {
                Ok(t) => Html(t).into_response(),
                Err(e) => internal_server_error(e),
            }
        }
        Err(e) => internal_server_error(e),
    }
}

#[tracing::instrument]
fn find_all_cached_files(cache_dir: PathBuf) -> io::Result<Vec<PathBuf>> {
    let files = fs::read_dir(&cache_dir)?;
    let all_cached_mp3s: Vec<_> = files
        .filter_map(|f| f.ok())
        .map(|f| f.path())
        .filter(|f| {
            f.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext == MUSIC_FORMAT_EXT)
                .unwrap_or(false)
        })
        .collect();
    tracing::debug!(cached_mp3s=?all_cached_mp3s, "cached mp3s");
    Ok(all_cached_mp3s)
}

#[tracing::instrument]
async fn build_cached_items(
    cache_dir: PathBuf,
    config: config::Subsonic,
) -> Result<BTreeMap<String, CachedItemMetadata>, io::Error> {
    let svc = SubsonicMusicSourceFactory::new(config).get_instance().await;
    let mut map = BTreeMap::new();
    let all_cached_mp3s = tokio::task::block_in_place(move || find_all_cached_files(cache_dir))?;
    let ids: Vec<_> = all_cached_mp3s
        .iter()
        .filter_map(|f| f.file_stem())
        .map(|f| f.to_string_lossy().to_string())
        .collect();

    let data = svc.lookup(ids).await;
    for (f, data) in all_cached_mp3s.into_iter().zip(data) {
        let file_id = f
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let size = f.metadata().unwrap().len();

        let val = match data {
            Ok(d) => CachedItemMetadata {
                id: file_id.clone(),
                title: d.title,
                artist: d.artist,
                duration: d.duration,
                size,
            },
            Err(e) => {
                tracing::warn!(msg="Error fetching metadata for cached item", id=file_id, e=?e);
                CachedItemMetadata {
                    id: file_id.clone(),
                    title: e.to_string(),
                    artist: "".into(),
                    duration: 0,
                    size,
                }
            }
        };
        map.insert(file_id, val);
    }
    Ok(map)
}

#[derive(Serialize, Deserialize)]
struct CachedItemMetadata {
    id: String,
    title: String,
    artist: String,
    duration: u64,
    size: u64,
}

fn internal_server_error<E: Error + Send + Sync + 'static>(e: E) -> Response {
    tracing::info!(err=?e, returning=?StatusCode::INTERNAL_SERVER_ERROR);
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
}
