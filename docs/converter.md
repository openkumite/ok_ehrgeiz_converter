# The converter

```sh
ehrgeiz_convert DISC [assets_ehrgeiz] [--jobs N]     # everything, and the viewer
ehrgeiz_convert serve [assets_ehrgeiz] [8080]        # the viewer on http://127.0.0.1:8080/, for this computer only
```

## The output

| Path | What |
|---|---|
| `models/fighters/NN_NAME_COSTUME[_detailed].glb` | the skinned fighter with its motions at 60 frames a second; `shared_motions.glb`: those all fighters use |
| `models/weapons/`, `models/quest_weapons/` | the fighters' projectiles and props; the quest's weapons and shields |
| `models/quest/NNN_NAME.glb` | the quest's hero, people and monsters with their motions |
| `models/minigames/` | the objects of the beach and panel games |
| `arenas/arena_NN[b].glb` | the fighting arenas; `b`: the variant of all modes but the arcade. Colors above 1 are lights |
| `arenas/quest_NN.glb` | the pieces of a quest map, side by side: the game joins them at random |
| `music/FILE_CHANNEL.ogg` | Opus, a file per XA channel, its trailing silence cut |
| `sfx/SET_BANK/PROGRAM_NOTE_RATE.wav` | each sound at the rate the game plays it at |
| `vfx/`, `images/` | effect sprites and small effect shapes; the other pictures |
| `video/NAME.mp4` | H.264 and AAC |
| `manifest.json` | `items` (tab, group, name, file, bytes) and `skipped` |
| `index.html`, `vendor/` | the viewer |

A fighter's second glTF scene, `alternate parts`, holds the hands and accessories the game swaps in during moves.

The output does not depend on `--jobs`, but the bytes of an MP4 can differ between runs (its pictures and sound do not).

## For a game pak

The library's `pack` writes only the files and the motions a game asks for, and needs no ffmpeg: a fighter's GLB then
also holds the shared motions, on that fighter's own skeleton, and the music is FLAC (`music/FILE_CHANNEL.flac`). It runs
on one thread too, so it works under WASI. The movies are not part of it.
[ok_ehrgeiz_pak_builder](https://github.com/openkumite/ok_ehrgeiz_pak_builder) uses it.

## The modules (`src/`)

| Module | What it reads |
|---|---|
| `disc` | the disc's files; the tables in the executables that split `ALLBIN.BIN` and the other archives |
| `ken` | the two compressions: run lengths with a history of values (first byte `0x0b`), and an LZSS with a 512-byte ring |
| `mesh`, `vram` | the models' command lists; TIM pictures and texture lists in a copy of video memory |
| `motion`, `pose` | the fighters' motions (prefix codes, curves) and the skeleton with its reaching limbs |
| `quest` | the quest mode's models, skeletons, blended joints and motions |
| `pack` | the part of the conversion for a game pak |
| `fighter`, `scene`, `glb` | the glTF writer and what goes through it |
| `bundle` | the search for pictures and small models in the nested, undocumented bundles |
| `audio` | VAB sound banks; XA music (ok_converter_common's decoder) and STR movies, encoded by ffmpeg |
| `serve` | the viewer's server (ok_converter_common has one as a program only, and it does not know Ogg or MP4) |

## Working on it

`sh check.sh commit` (the pre-commit hook): `cargo fmt`, clippy with warnings as errors, the tests; `sh check.sh push`
(the pre-push hook) adds `cargo deny`. The hooks install themselves on the first `cargo test` in a git checkout.

## Known gaps

- Effects are sprites and shapes only: the game's code moves them, and that is not converted.
- Matched by hand, as no table was found: the quest's monsters and their motions, the quest weapons and their textures,
  ten arena names.
- The textures of the unnamed beast's second costume are not on the disc, so it is skipped.
- An arena's changing textures have materials of their own, named by kind and pace from the disc's table: `scroll N`, the
  rows go down by N/16 a frame; `ramp N`, the palette goes from black to full (N of 256 and more) or back in N % 256
  frames; `pulse N`, it darkens to N / 256 sixteenths and back in N % 256 frames; `blink N`, its colours change places
  every N frames. An arena's joints have nodes `objectNN.JOINT`; how the game moves them is in its program, not here.
- Arena files 335, 337 and 351 have no textures and 352 and 353 look unfinished: they are left out.
- About 100 small models without a texture in their file are skipped (most are copies of the fighters for the minigames).
- One sequenced tune (SEQ) is not converted.
- A picture with several palettes comes out in its first one, unless a sprite table names another.
- Only the USA release is supported.
