{ lib, rustPlatform, pkg-config, cmake, clang, mold, libclang, makeWrapper, patchelf
, wayland, libxkbcommon, vulkan-loader, libGL, fontconfig, freetype
, bubblewrap, libnotify, geist-font, runCommand }:
let
  libs = [ wayland libxkbcommon vulkan-loader libGL fontconfig freetype ];
  fonts = runCommand "lumen-fonts" { } ''
    mkdir -p $out
    find ${geist-font}/share/fonts \( -name 'Geist-*.otf' -o -name 'GeistMono-*.otf' -o -name 'Geist-*.ttf' -o -name 'GeistMono-*.ttf' \) -exec cp -n {} $out/ \;
    test -n "$(ls $out)"
  '';
in
rustPlatform.buildRustPackage {
  pname = "lumen";
  version = "0.1.0";
  src = lib.fileset.toSource { root = ./.; fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./crates ]; };
  cargoLock = { lockFile = ./Cargo.lock; allowBuiltinFetchGit = true; };
  nativeBuildInputs = [ pkg-config cmake clang mold makeWrapper patchelf ];
  buildInputs = libs;
  dontUseCmakeConfigure = true;
  LIBCLANG_PATH = "${libclang.lib}/lib";
  RUSTFLAGS = "-C link-arg=-fuse-ld=mold";
  cargoBuildFlags = [ "-p" "lumen-app" "-p" "lumend" ];
  # The tests need user namespaces and a GPU: tests/ runs them outside the Nix sandbox.
  doCheck = false;
  # GPUI opens these at run time. In the binary and not in LD_LIBRARY_PATH, so that programs
  # Lumen starts do not inherit them.
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath libs} $out/bin/lumen
    wrapProgram $out/bin/lumen --set-default LUMEN_FONTS ${fonts}
    wrapProgram $out/bin/lumend --set-default LUMEN_BWRAP ${bubblewrap}/bin/bwrap --suffix PATH : ${lib.makeBinPath [ libnotify ]}
  '';
  meta = { license = lib.licenses.gpl3Plus; mainProgram = "lumen"; platforms = [ "x86_64-linux" ]; };
}
