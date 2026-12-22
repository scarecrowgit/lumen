# `nix-build`: the package. nixpkgs is the same commit as in shell.nix.
{ pkgs ? import (builtins.fetchTarball {
    url = "https://github.com/NixOS/nixpkgs/archive/56c02bc00adcf003215cc4bd996d6efaf4cff188.tar.gz";
    sha256 = "sha256-9i/VTdusq/+NM/tz+J1Re+ojkMB8MBf0QshnYfzHz30=";
  }) { } }:
pkgs.callPackage ./package.nix { }
