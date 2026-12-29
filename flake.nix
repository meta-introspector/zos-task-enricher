{
  description = "tile-service — one tile plugin, every delivery form (.so, wasm ABI, Rust browser app, FFI, ZOS verb, HTTP, systemd, p2p)";

  inputs = {
    # The local nixpkgs mirror the other flakes in this tree use, so evaluation
    # works without network.
    nixpkgs.url = "git+file:///mnt/data1/git/github.com/NixOS/nixpkgs.git?ref=master";
    crane.url = "github:ipetkov/crane/8833b7dc3c7426ce1110ed6fed31b6f63d74f2dc";
  };

  outputs =
    { self, nixpkgs, crane }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};

      # The crates for tile-webapp come from nora, the local registry, over
      # HTTPS. Cargo.lock names the crates.io source, so point that source's
      # downloads at nora; the sha256 in Cargo.lock still checks the bytes.
      # vendor/ is not tracked; the vendored crates are published to nora.
      craneLibOrig = crane.mkLib pkgs;
      craneLib = craneLibOrig.appendCrateRegistries [
        (craneLibOrig.registryFromDownloadUrl {
          indexUrl = "https://github.com/rust-lang/crates.io-index";
          dl = "https://solana.solfunmeme.com/nora/cargo/api/v1/crates/{crate}/{version}/download";
        })
      ];

      src = pkgs.lib.cleanSourceWith {
        src = ./.;
        filter =
          path: _type:
          let
            base = baseNameOf (toString path);
          in
          !(builtins.elem base [
            ".cargo"
            "vendor"
            "target"
            "dist"
            "blocks"
            "result"
            # staged by scripts/build.sh, never part of the source
            "tile_plugin_wasm.wasm"
            "tile_webapp.js"
            "tile_webapp_bg.wasm"
            "cas"
            "app.car"
            "tile_cas.js"
          ]);
      };

      # The vendored crate sources come from crane's vendorCargoDeps, which
      # fetches each crate from nora. `--locked --offline` keeps the build
      # reproducible: the lockfile is committed and the crate sources are in
      # the store; the app's wasm-bindgen and web-sys are the only external
      # crates.
      cargoVendorDir = craneLib.vendorCargoDeps { inherit src; };

      rustBuild =
        {
          pname,
          cargoArgs,
          installPhase,
          buildPhase ? null,
          extraInputs ? [ ],
          env ? { },
        }:
        # `stdenv`, not `stdenvNoCC`: a cdylib and the binaries need a `cc` to
        # link with, even though no crate is compiled by anything but rustc.
        pkgs.stdenv.mkDerivation {
          inherit pname installPhase;
          version = "0.1.0";
          inherit src;
          nativeBuildInputs = [
            pkgs.cargo
            pkgs.rustc
          ] ++ extraInputs;
          dontConfigure = true;
          buildPhase =
            if buildPhase != null then
              buildPhase
            else
              ''
                runHook preBuild
                export CARGO_HOME="$TMPDIR/cargo-home"
                mkdir -p "$CARGO_HOME"
                cat ${cargoVendorDir}/config.toml >> "$CARGO_HOME/config.toml"
                ${pkgs.lib.concatStringsSep "\n" (
                  pkgs.lib.mapAttrsToList (name: value: "export ${name}=${pkgs.lib.escapeShellArg value}") env
                )}
                cargo build --release --locked --offline ${cargoArgs}
                runHook postBuild
              '';
        };
    in
    {
      packages.${system} = {
        default = self.packages.${system}.tile-server;

        # Forms 4, 5, 7: the service, its ZOS verbs and the p2p router.
        tile-server = rustBuild {
          pname = "tile-service";
          cargoArgs = "-p tile-server -p zos-plugin -p tile-ffi";
          installPhase = ''
            mkdir -p $out/bin
            cp target/release/tile-server target/release/zos-plugin target/release/tile-ffi $out/bin/
          '';
        };

        # Form 1: the pastebin-loadable shared object.
        tile-plugin = rustBuild {
          pname = "tile-plugin";
          cargoArgs = "-p tile-plugin-cdylib";
          installPhase = ''
            mkdir -p $out/lib
            cp target/release/libtile_plugin.so $out/lib/
          '';
        };

        # Form 2: the wasm module the Worker and the static app instantiate.
        tile-plugin-wasm = rustBuild {
          pname = "tile-plugin-wasm";
          cargoArgs = "--target wasm32-unknown-unknown -p tile-plugin-wasm";
          extraInputs = [ pkgs.lld ];
          env = {
            CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER = "${pkgs.lld}/bin/lld";
          };
          installPhase = ''
            mkdir -p $out/lib $out/share/tile-service/web
            cp target/wasm32-unknown-unknown/release/tile_plugin_wasm.wasm $out/lib/
            cp target/wasm32-unknown-unknown/release/tile_plugin_wasm.wasm $out/share/tile-service/web/
          '';
        };

        # The browser app: the tile UI written in Rust, compiled to wasm32 and
        # post-processed by the pinned wasm-bindgen, installed beside the page
        # that mounts it. `tile-server --web ''${out}/share/tile-service/web`
        # serves it straight from the store.
        tile-webapp = rustBuild {
          pname = "tile-webapp";
          cargoArgs = "--target wasm32-unknown-unknown -p tile-webapp";
          extraInputs = [
            pkgs.lld
            pkgs.wasm-bindgen-cli
            pkgs.binaryen
          ];
          env = {
            CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER = "${pkgs.lld}/bin/lld";
          };
          buildPhase = ''
            runHook preBuild
            export CARGO_HOME="$TMPDIR/cargo-home"
            mkdir -p "$CARGO_HOME"
            cat ${cargoVendorDir}/config.toml >> "$CARGO_HOME/config.toml"
            export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER="${pkgs.lld}/bin/lld"
            cargo build --release --locked --offline --target wasm32-unknown-unknown -p tile-webapp
            # The splitter/CAR writer is a host binary in the same workspace.
            cargo build --release --locked --offline -p tile-cas
            wasm-bindgen \
              --target web --no-typescript \
              --out-dir web --out-name tile_webapp \
              target/wasm32-unknown-unknown/release/tile_webapp.wasm
            wasm-opt -Oz \
              --enable-bulk-memory --enable-nontrapping-float-to-int \
              --enable-sign-ext --enable-mutable-globals \
              --enable-reference-types --enable-multivalue \
              -o web/tile_webapp_bg.wasm.opt web/tile_webapp_bg.wasm
            mv web/tile_webapp_bg.wasm.opt web/tile_webapp_bg.wasm
            target/release/tile-cas split web \
              web/tile_webapp_bg.wasm web/index.html web/app.js web/tile_webapp.js
            runHook postBuild
          '';
          installPhase = ''
            mkdir -p $out/share/tile-service/web
            cp web/index.html web/app.js $out/share/tile-service/web/
            cp web/tile_webapp.js web/tile_webapp_bg.wasm $out/share/tile-service/web/
            cp web/tile_cas.js web/app.car $out/share/tile-service/web/
            cp -r web/cas $out/share/tile-service/web/
          '';
        };

        # Everything that can be staged, in one store path.
        all = pkgs.symlinkJoin {
          name = "tile-service-all";
          paths = [
            self.packages.${system}.tile-server
            self.packages.${system}.tile-plugin
            self.packages.${system}.tile-plugin-wasm
            self.packages.${system}.tile-webapp
          ];
        };
      };

      apps.${system}.default = {
        type = "app";
        program = "${self.packages.${system}.tile-server}/bin/tile-server";
      };

      checks.${system}.tests = rustBuild {
        pname = "tile-service-tests";
        cargoArgs = "--workspace";
        # `cargo test` in place of `cargo build`: same tree, and the ABI tests
        # in tile-plugin-wasm run on the host.
        buildPhase = ''
          runHook preBuild
          export CARGO_HOME="$TMPDIR/cargo-home"
          mkdir -p "$CARGO_HOME"
          cat ${cargoVendorDir}/config.toml >> "$CARGO_HOME/config.toml"
          cargo test --release --locked --offline --workspace
          runHook postBuild
        '';
        installPhase = "mkdir -p $out";
      };

      devShells.${system}.default = pkgs.mkShell {
        buildInputs = [
          pkgs.cargo
          pkgs.rustc
          pkgs.lld
          pkgs.wasm-bindgen-cli
          pkgs.binaryen
          pkgs.curl
          pkgs.jq
        ];
        shellHook = ''
          echo "★ tile-service: cargo $(cargo --version | cut -d' ' -f2), wasm32 + lld + wasm-bindgen ready"
          echo "  ./scripts/build.sh   → dist/ (.so, wasm ABI, app wasm, tile-server, zos-plugin, tile-ffi)"
        '';
      };
    };
}
