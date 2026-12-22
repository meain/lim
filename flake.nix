{
  description = "lim: GPUI spike";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      systems = [ "aarch64-darwin" "x86_64-darwin" "x86_64-linux" "aarch64-linux" ];
      each = f: nixpkgs.lib.genAttrs systems (system: f (import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
        # The Claude adapter depends on the unfree claude-code.
        config.allowUnfreePredicate = pkg:
          builtins.elem (nixpkgs.lib.getName pkg) [ "claude-code" "claude-agent-acp" ];
      }));
    in {
      devShells = each (pkgs:
        let
          rust = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          linux = with pkgs; [
            fontconfig freetype libxkbcommon wayland vulkan-loader alsa-lib
            xorg.libX11 xorg.libxcb openssl
          ];
        in {
          default = pkgs.mkShell {
            packages = [ rust pkgs.pkg-config pkgs.cmake pkgs.git pkgs.claude-agent-acp ]
              ++ pkgs.lib.optionals pkgs.stdenv.isLinux linux;
            # Built into lim-server, to find the adapter outside this shell.
            LIM_CLAUDE_ACP_FALLBACK = "${pkgs.claude-agent-acp}/bin/claude-agent-acp";
            LD_LIBRARY_PATH = pkgs.lib.optionalString pkgs.stdenv.isLinux
              (pkgs.lib.makeLibraryPath linux);
          };
        });
    };
}
