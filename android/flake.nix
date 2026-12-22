{
  description = "Lim Android app";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      systems = [ "aarch64-darwin" "x86_64-darwin" "x86_64-linux" ];
      each = f: nixpkgs.lib.genAttrs systems (system: f (import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
        config = { allowUnfree = true; android_sdk.accept_license = true; };
      }));
      shell = pkgs: emulator:
        let
          abi = if pkgs.stdenv.hostPlatform.isAarch64 then "arm64-v8a" else "x86_64";
          android = pkgs.androidenv.composeAndroidPackages {
            platformVersions = [ "35" ];
            buildToolsVersions = [ "35.0.0" ];
            includeNDK = true;
            includeEmulator = emulator;
            includeSystemImages = emulator;
            systemImageTypes = [ "default" ];
            abiVersions = [ abi ];
          };
          sdk = "${android.androidsdk}/libexec/android-sdk";
          # Keep the channel in step with ../rust-toolchain.toml.
          rust = pkgs.rust-bin.stable."1.100.1".minimal.override {
            targets = [ "aarch64-linux-android" "x86_64-linux-android" ];
          };
        in pkgs.mkShell {
          packages = [ rust pkgs.cargo-ndk pkgs.jdk17 pkgs.gradle_8 android.androidsdk ];
          ANDROID_HOME = sdk;
          ANDROID_SDK_ROOT = sdk;
          JAVA_HOME = pkgs.jdk17.home;
          shellHook = ''
            export ANDROID_NDK_HOME="${sdk}/ndk-bundle"
          '';
        };
    in {
      devShells = each (pkgs: {
        default = shell pkgs false;
        emulator = shell pkgs true;
      });
    };
}
