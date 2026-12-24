
{
  pkgs,
  lib,
  config,
  ...
}:
{
  # devenv.sh/packages/
  packages = [
    pkgs.git
    pkgs.helix
    pkgs.rust-analyzer
    pkgs.tombi
    pkgs.typescript-language-server
    pkgs.superhtml
  ];

  # devenv.sh/languages/
  languages = {
    rust.enable = true;
    rust.components = [
      "rustc"
      "cargo"
      "clippy"
      "rustfmt"
      "rust-analyzer"
    ];
    rust.lsp.enable = true;
  };

  # See full reference at https://devenv.sh/reference/options/
}
