# Dev shell. nixpkgs is pinned, so GPUI always builds with the same rustc and system libraries.
{ pkgs ? import (builtins.fetchTarball {
    url = "https://github.com/NixOS/nixpkgs/archive/56c02bc00adcf003215cc4bd996d6efaf4cff188.tar.gz";
    sha256 = "sha256-9i/VTdusq/+NM/tz+J1Re+ojkMB8MBf0QshnYfzHz30=";
  }) { } }:
let
  libs = with pkgs; [ wayland libxkbcommon vulkan-loader libGL fontconfig freetype ];
in
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [
    cargo rustc clippy rustfmt pkg-config cmake clang mold perl git
    bubblewrap python3 curl
    # the headless test session
    sway grim wtype wlrctl wl-clipboard
    # the system's folder window, with a script in place of a file manager
    dbus xdg-desktop-portal xdg-desktop-portal-termfilechooser
  ];
  buildInputs = libs;
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath libs;
  LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
  RUSTFLAGS = "-C link-arg=-fuse-ld=mold";
  FONTCONFIG_FILE = pkgs.makeFontsConf { fontDirectories = with pkgs; [ geist-font dejavu_fonts ]; };
  PORTALS = "${pkgs.xdg-desktop-portal}/libexec/xdg-desktop-portal ${pkgs.xdg-desktop-portal-termfilechooser}/libexec/xdg-desktop-portal-termfilechooser ${pkgs.xdg-desktop-portal-termfilechooser}/share/xdg-desktop-portal/portals";
  CARGO_INCREMENTAL = "0";
}
