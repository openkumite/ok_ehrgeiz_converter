# ok_ehrgeiz_converter

Converts your own Ehrgeiz: God Bless the Ring disc (PlayStation, USA, SLUS-00809) into open formats: the fighters with
their motions, their weapons, the monsters and people of the quest mode, the arenas and the quest's map pieces as glTF;
the music as Ogg Opus, the voices and effects as WAV, the movies as MP4, the pictures as PNG; with a browser viewer for
all of it. One of the converters of OpenKumite (an open-source 3D fighting game engine, a separate project).

> **Unofficial.** ok_ehrgeiz_converter is not affiliated with, endorsed or sponsored by Square Enix, Bandai Namco
> Entertainment or DreamFactory. EHRGEIZ, FINAL FANTASY and the characters' names are trademarks of their owners;
> PlayStation is a trademark of Sony Interactive Entertainment. This repository contains no game data: you need your
> own legally obtained copy, which the converter reads on your computer. Do not ask for, or share, disc images or
> converted files.

## Use

You need [Rust](https://rustup.rs) and [ffmpeg](https://ffmpeg.org) (with libopus and libx264) on the PATH.

```sh
cargo build --release
target/release/ehrgeiz_convert "Ehrgeiz (USA).cue"      # into assets_ehrgeiz/ (about 640 MB)
target/release/ehrgeiz_convert serve                    # the viewer: http://127.0.0.1:8080/
```

The disc image is in any format ok_converter_common's `disc` module reads: a `.cue` with its `.bin` files, `.chd`,
`.ccd`/`.img`, `.mds`/`.mdf`, `.ecm`, a popstation `EBOOT.PBP`, or an `.iso`; or any of them in an archive (`.zip`,
`.7z`, `.tar`, `.gz`, `.xz`, `.zst`: unpacked into a temporary file first). An `.iso` keeps only each sector's 2048
bytes of data: no music and no movies come from it.

The output, the modules and what is missing are in [docs/converter.md](docs/converter.md).

## The library

`convert(ctx, disc)`: the disc's data track (a `DiscFile` of ok_converter_common) into `ctx.out`, any `Vfs`, on
`ctx.jobs` threads. OpenKumite does not use it yet: there is no pack, and no install of these fighters into the game.

## Repository

| | |
|---|---|
| `src/` | the converter; `src/main.rs`: `ehrgeiz_convert` |
| `viewer/` | the browser viewer, built into the converter and written beside the converted files |
| `docs/converter.md` | the tool, the output, the modules, the known gaps |

It depends on [ok_converter_common](https://github.com/openkumite/ok_converter_common). `sh check.sh` runs the checks.

## Releases

A tag `vX.Y.Z` (Cargo.toml's version; only organisation admins push `v*` tags) publishes a release: `ehrgeiz_convert`
for Linux (amd64, arm64), Windows and macOS (universal), with SHA256SUMS (`.github/workflows/release.yml`). `main`
takes pull requests only, its CI passing; Dependabot opens one grouped pull request a week.

## License

MIT ([LICENSE](LICENSE)). Third-party work: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
