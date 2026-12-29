//! Converts the PlayStation disc of Ehrgeiz: God Bless the Ring (USA, SLUS-00809) into glTF, PNG, Ogg Opus, WAV and MP4,
//! with a browser viewer: [`convert`]; or only what a game needs: [`pack`]. docs/converter.md describes the output and the modules.

mod audio;
mod bundle;
mod disc;
mod fighter;
mod glb;
mod ken;
mod mesh;
mod motion;
mod pack;
mod pose;
mod quest;
mod scene;
pub mod serve;
mod vram;

pub use pack::{Wanted, pack};

use anyhow::{Context, Result, ensure};
use disc::*;
use ok_converter_common::io::{Ctx, DiscFile};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    process::Command,
    sync::Mutex,
};
use vram::Vram;

/// By the game's character number. The disc calls number 5 only "?".
const FIGHTERS: [&str; 18] = [
    "Rio",
    "Han Daehan",
    "Godhand",
    "Lee Shuwen",
    "Dasher Inoba",
    "Unnamed beast",
    "Sasuke",
    "Naseem",
    "Yoko",
    "Jo",
    "Cloud Strife",
    "Tifa Lockhart",
    "Django",
    "Sephiroth",
    "Koji Masuda",
    "Clair Andrews",
    "Yuffie Kisaragi",
    "Vincent Valentine",
];

/// Names shown by the game, matched by eye to its preview pictures; the others have no picture.
const ARENAS: [(usize, &str); 10] = [
    (3, "Dome"),
    (4, "Train"),
    (5, "Shelter"),
    (7, "Coliseum"),
    (9, "Roof"),
    (10, "Underground"),
    (14, "Hong Kong"),
    (15, "Elevator"),
    (16, "Dig"),
    (17, "Airship"),
];

const COSTUMES: u32 = 0x800e_6f50;
const WEAPON_TEXTURES: u32 = 0x800e_8194;
const MOTION_BANKS: u32 = 0x800e_7de4;
const VOICE_BANKS: u32 = 0x800e_58d8;
const ARENA_FILES: u32 = 0x800e_5a20;

/// Quest skeletons and the motion banks made for them, matched by motion names and joint counts: the disc has no table for this.
const QUEST_BANKS: [(&str, &str, &[usize]); 26] = [
    ("STN_REX", "Rex", &[254]),
    ("STN_DRG_M", "Medium dragon", &[250]),
    ("STN_DRG_L", "Large dragon", &[251]),
    ("STN_DRG_S", "Small dragon", &[232]),
    ("STN_PNX", "Phoenix", &[252]),
    ("STN_OCT", "Octopus", &[244]),
    ("STN_LAM", "Lamia", &[243]),
    ("STN_GAR", "Gargoyle", &[246, 262]),
    ("STN_MINO", "Minotaur", &[247]),
    ("STN_CYC", "Cyclops", &[248]),
    ("STN_EYE", "Eye", &[234]),
    ("STN_SLIME", "Slime", &[231]),
    ("STN_BOX", "Box", &[240]),
    ("STN_BAT", "Bat", &[241]),
    ("STN_DOG_S", "Dog", &[235]),
    ("STN_BEAR", "Bear", &[237]),
    ("STN_APE", "Ape", &[238]),
    ("STN_MOLE", "Mole", &[233]),
    ("STN_PHANTOM", "Phantom", &[253]),
    ("STN_LIZ", "Lizard", &[239]),
    ("STN_CRO", "Crocodile", &[242]),
    ("STN_MOA", "Moa", &[245]),
    ("STN_DINO", "Dinosaur", &[249]),
    ("STN_DOO", "Doo", &[236]),
    ("STN_RPG", "Humanoid", &[236]),
    ("STN_HERO", "Hero", &[228]),
];

type Job<'a> = (String, Box<dyn Fn() -> Result<Vec<Value>> + Send + Sync + 'a>);

/// Converts the disc into `ctx.out`, with the viewer (`index.html`) and `manifest.json`: everything converted, and what
/// was skipped. Music and movies need `ffmpeg` on the PATH, and an image that keeps whole sectors.
pub fn convert(ctx: &Ctx, data: &dyn DiscFile) -> Result<()> {
    let streams = data.whole_sectors();
    ensure!(
        !streams || Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()),
        "ffmpeg is required for music and movies, but it was not found"
    );
    let disc = Files::open(data)?;
    let exe = Exe::new(disc.read("EZ00.EXE")?)?;
    let rpg_exe = Exe::new(disc.read("RPG00.EXE")?)?;
    let raw = |n: &str| disc.read(n);
    let (all_bin, rpg_bin, top_bin, flag_bin, panel_bin) =
        (raw("ALLBIN.BIN")?, raw("RPGBIN.BIN")?, raw("TOPBIN.BIN")?, raw("BFLGBIN.BIN")?, raw("PNLBIN.BIN")?);
    let all = archive(&exe, 0x800e_5b98, 576, &all_bin)?;
    let rpg = archive(&rpg_exe, 0x8009_cc34, 446, &rpg_bin)?;
    let flag = archive(&Exe::new(raw("BATFLG00.EXE")?)?, 0x8007_4e28, 72, &flag_bin)?;
    let panel = archive(&Exe::new(raw("BATPNL00.EXE")?)?, 0x8007_8db8, 73, &panel_bin)?;
    // This archive's table was not found, so every sector is tried as the start of a file.
    let top: Vec<Vec<u8>> = (0..top_bin.len()).step_by(2048).map(|o| top_bin[o..].to_vec()).collect();
    let tables = motion::Tables::new(&exe);

    let save = &|file: &str, d: &[u8]| ctx.out.write(file, d);
    // Pictures and small models occur many times on the disc. They are kept until all are known, so that the copy which
    // is written does not depend on the threads.
    let pending = &Mutex::new(HashMap::new());
    let keep = &|path: &str, d: Vec<u8>| {
        pending.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_string(), d);
    };
    let mut jobs: Vec<Job> = vec![];

    // Fighters
    let (all, rpg, exe, tables, disc) = (&all, &rpg, &exe, &tables, &disc);
    let mut done = HashSet::new();
    for (c, name) in FIGHTERS.iter().enumerate() {
        let bank = u16le(exe.at(MOTION_BANKS), c * 4 + 2) as usize & 0x3fff;
        for costume in 0..2 {
            for (slot, detail) in [(1, ""), (2, ", detailed")] {
                let file = u16le(exe.at(COSTUMES), (c * 8 + costume * 4 + slot) * 2) as usize & 0x3fff;
                // Several characters have no separate detailed model: the entry repeats the other one, or comes without textures.
                if !done.insert(file) || (slot == 2 && ken::unpack(sections(&all[file])?[2])?.len() <= 4) {
                    continue;
                }
                let label = format!("{name}, costume {}{detail}", costume + 1);
                jobs.push((
                    label.clone(),
                    Box::new(move || {
                        let mut motions = fighter_motions(&all[bank], None, tables, "Move", &|_| true)?;
                        // A second, smaller bank per character.
                        motions.extend(fighter_motions(&all[312 + c], None, tables, "Extra", &|_| true)?);
                        let path = format!(
                            "models/fighters/{c:02}_{}_{}{}.glb",
                            slug(name),
                            costume + 1,
                            if slot == 2 { "_detailed" } else { "" }
                        );
                        save(&path, &fighter::glb(exe, c, &all[file], &motions)?)?;
                        Ok(vec![json!({"tab": "models", "group": "Fighters", "name": label, "file": path})])
                    }),
                ));
            }
            jobs.push((format!("{name}, costume {} weapons", costume + 1), Box::new(move || {
                let s = sections(&all[u16le(exe.at(COSTUMES), (c * 8 + costume * 4 + 1) * 2) as usize & 0x3fff])?;
                let mut v = Vram::new();
                v.load_chunks(&ken::unpack(s[2])?)?;
                let textures = u32le(exe.at(WEAPON_TEXTURES), (c * 2 + costume) * 4) as usize;
                v.load_chunks(&scene::plain(&all[textures])?)?;
                let objects: Vec<_> = (6..s.len()).step_by(2).filter(|&i| s[i].len() > 8).map(|i| (format!("item{:02}", i / 2 - 2), s[i])).collect();
                let Some(g) = scene::glb(&objects, &v, true)? else { return Ok(vec![]) };
                ensure!(v.missing.get() < 20_000, "textures are not on the disc");
                let path = format!("models/weapons/{c:02}_{}_{}.glb", slug(name), costume + 1);
                save(&path, &g)?;
                Ok(vec![json!({"tab": "models", "group": "Fighter weapons", "name": format!("{name}, costume {}", costume + 1), "file": path})])
            })));
        }
    }
    jobs.push(("shared motions".into(), Box::new(move || {
        let mut motions = shared_motions(all, tables, &|_| true)?;
        motions.extend(fighter_motions(&all[330], None, tables, "Extra", &|_| true)?);
        save("models/fighters/shared_motions.glb", &fighter::glb(exe, 1, &all[126], &motions)?)?;
        Ok(vec![json!({"tab": "models", "group": "Fighters", "name": "Motions shared by all fighters", "file": "models/fighters/shared_motions.glb"})])
    })));

    // Quest-mode characters
    for f in 28..175 {
        jobs.push((
            format!("quest model {f}"),
            Box::new(move || {
                let m = quest::Model::parse(&rpg[f])?;
                let (skeleton, joints) = m.skeleton();
                let key = if skeleton == "STN_RPG" && matches!(f, 28..=31 | 172..=174) { "STN_HERO" } else { skeleton };
                let &(_, name, banks) =
                    QUEST_BANKS.iter().find(|b| b.0 == key).with_context(|| format!("unknown skeleton {skeleton}"))?;
                let people = 255..=261;
                let (name, banks) = if key == "STN_RPG" && (159..=169).contains(&f) {
                    ("Townsperson", people.collect())
                } else {
                    (name, banks.to_vec())
                };
                let mut motions = vec![];
                for b in banks {
                    motions.extend(quest::bank(&rpg[b])?);
                }
                ensure!(motions.iter().all(|x| x.joints() == joints), "motions do not fit the skeleton");
                let path = format!("models/quest/{f:03}_{}.glb", slug(name));
                save(&path, &m.glb(&motions)?)?;
                Ok(vec![json!({"tab": "models", "group": "Quest mode", "name": format!("{name} {f}"), "file": path})])
            }),
        ));
    }

    jobs.push(("quest weapons".into(), Box::new(move || {
        // Texture sets by palette column: weapons use the first, shields the fourth. Meshes and textures are in the same order.
        let sets = sections(&rpg[8])?;
        let mut used = [0; 4];
        let mut out = vec![];
        for (i, packed) in sections(&rpg[9])?.into_iter().enumerate() {
            let d = scene::plain(packed)?;
            let m = mesh::parse(&d, mesh::body_header(&d)?.context("no mesh")?)?;
            let clut = m.parts.iter().flat_map(|p| &p.1).find_map(|f| f.tex).context("no texture")?.1;
            let set = match clut & 63 { 0 => 0, 1 => 1, 3 => 2, _ => 3 };
            let textures = sections(sets[set])?;
            let mut v = Vram::new();
            v.load_chunks(textures[used[set].min(textures.len() - 1)])?;
            used[set] += 1;
            let Some(g) = scene::glb(&[("weapon".into(), &d[..])], &v, false)? else { continue };
            let path = format!("models/quest_weapons/{i:02}.glb");
            save(&path, &g)?;
            out.push(json!({"tab": "models", "group": "Quest weapons and shields", "name": format!("{} {i:02}", if set == 3 { "Shield" } else { "Weapon" }), "file": path}));
        }
        Ok(out)
    })));

    // Arenas. The second list is the variant used by the other game modes.
    // Left out: 335, 337 and 351 have no textures on the disc, 352 and 353 are unfinished rooms.
    let mut seen = HashSet::from([335, 337, 351, 352, 353]);
    for (list, suffix) in [(ARENA_FILES, ""), (ARENA_FILES + 23 * 4, "b")] {
        for id in 0..23 {
            let f = u32le(exe.at(list), id * 4) as usize;
            if !(334..370).contains(&f) || !seen.insert(f) {
                continue;
            }
            jobs.push((format!("arena {f}"), Box::new(move || {
                let Some(g) = arena(exe, all, id, f)? else { return Ok(vec![]) };
                let path = format!("arenas/arena_{id:02}{suffix}.glb");
                save(&path, &g)?;
                Ok(vec![json!({"tab": "arenas", "group": "Fighting arenas", "name": format!("Arena {id:02}{suffix} {}", ARENAS.iter().find(|a| a.0 == id).map_or("", |a| a.1)).trim_end(), "file": path})])
            })));
        }
    }
    for f in 335..360 {
        jobs.push((format!("quest map {f}"), Box::new(move || {
            let s = sections(&rpg[f])?;
            let n = u32le(s[0], 0) as usize;
            let at = |i: usize| if i < n { u32le(s[0], 4 + i * 4) as usize } else { s[0].len() };
            let mut v = Vram::new();
            v.load_chunks(s[1])?;
            let objects = (0..n).map(|i| Ok((format!("piece{i:02}"), s[0].get(at(i)..at(i + 1)).context("bad map piece")?))).collect::<Result<Vec<_>>>()?;
            let Some(g) = scene::glb(&objects, &v, true)? else { return Ok(vec![]) };
            let path = format!("arenas/quest_{:02}.glb", f - 334);
            save(&path, &g)?;
            Ok(vec![json!({"tab": "arenas", "group": "Quest maps (sets of pieces)", "name": format!("Quest map {:02}", f - 334), "file": path})])
        })));
    }

    // Pictures and small models in everything that is left
    let bundles = all
        .iter()
        .enumerate()
        .filter(|(i, _)| fight_bundle(*i))
        .map(|(i, d)| ("fight", i, d))
        .chain(
            rpg.iter()
                .enumerate()
                .filter(|(i, _)| !matches!(i, 8..=11 | 28..=174 | 228..=262 | 335..=359))
                .map(|(i, d)| ("quest", i, d)),
        )
        .chain(top.iter().enumerate().map(|(i, d)| ("title", i, d)))
        .chain(flag.iter().enumerate().map(|(i, d)| ("flag", i, d)))
        .chain(panel.iter().enumerate().map(|(i, d)| ("panel", i, d)));
    for (set, i, d) in bundles {
        let group = match set {
            "fight" => "Fighting mode",
            "quest" => "Quest mode",
            "title" => "Title screen",
            "flag" => "Beach minigames",
            _ => "Panel minigame",
        };
        jobs.push((format!("{set} file {i}"), Box::new(move || {
            let (mut v, mut found, mut out) = (Vram::new(), bundle::Found::default(), vec![]);
            bundle::walk(d, &format!("{set}_{i:03}"), &mut v, &mut found);
            for (name, image) in &found.images {
                let png = image.png()?;
                if image.px.as_chunks::<4>().0.iter().all(|p| p == &image.px[..4]) { continue; }
                // Files seen to hold sparks, flames, orbs and other battle effects.
                let effect = matches!((set, i), ("fight", 52 | 81 | 85 | 87 | 107 | 376) | ("quest", 12));
                let tab = if effect { "vfx" } else { "images" };
                let path = format!("{tab}/{name}.png");
                keep(&path, png);
                out.push(json!({"tab": tab, "group": group, "name": name, "file": path, "info": format!("{} × {}", image.w, image.h)}));
            }
            for (name, d) in &found.meshes {
                v.missing.set(0);
                let g = match scene::glb(&[(name.clone(), &d[..])], &v, false) {
                    Ok(Some(g)) => g,
                    Ok(None) => continue,
                    Err(e) => { ctx.log(&format!("skipped mesh {name}: {e:#}")); continue }
                };
                if v.missing.get() > 0 { ctx.log(&format!("skipped mesh {name}: its texture is not in the same file")); continue; }
                let tab = if matches!(set, "flag" | "panel") { "models" } else { "vfx" };
                let path = format!("{tab}/{}{name}.glb", if tab == "models" { "minigames/" } else { "" });
                keep(&path, g);
                out.push(json!({"tab": tab, "group": if tab == "vfx" { "Effect and helper shapes" } else { group }, "name": name, "file": path}));
            }
            Ok(out)
        })));
    }

    // Sound effects
    let voices: Vec<usize> = (0..19).map(|c| u32le(exe.at(VOICE_BANKS), c * 12 + 4) as usize).collect();
    for (set, d) in
        [("fight", &all_bin), ("quest", &rpg_bin), ("title", &top_bin), ("flag", &flag_bin), ("panel", &panel_bin)]
    {
        for (n, (o, sounds)) in audio::banks(d).into_iter().enumerate() {
            let sounds = sounds.with_context(|| format!("sound bank at {o:#x} of {set}"))?;
            let table = exe.at(0x800e_5b98);
            let file = (0..576).find(|&i| set == "fight" && (u32le(table, i * 8) >> 8) as usize * 2048 == o);
            let users: Vec<&str> = voices
                .iter()
                .enumerate()
                .filter(|v| Some(*v.1) == file)
                .filter_map(|v| FIGHTERS.get(v.0).copied())
                .collect();
            let group = if users.is_empty() {
                format!(
                    "{} bank {}",
                    match set {
                        "fight" => "Fighting mode",
                        "quest" => "Quest mode",
                        "title" => "Title screen",
                        "flag" => "Beach minigames",
                        _ => "Panel minigame",
                    },
                    n + 1
                )
            } else {
                users.join(", ")
            };
            jobs.push((format!("sounds {group}"), Box::new(move || sounds.iter().map(|s| {
                let path = sound_path(set, n, s);
                save(&path, &audio::wav(s))?;
                Ok(json!({"tab": "sfx", "group": group, "name": format!("Program {}, note {}", s.program, s.note), "file": path, "info": format!("{:.2} s", s.samples.len() as f64 / s.rate as f64)}))
            }).collect())));
        }
    }

    // Music and movies
    if !streams {
        ctx.log("no music and no movies: this image keeps only 2048 bytes of each sector");
    }
    for (file, &(lba, size)) in disc.files.iter().filter(|_| streams) {
        let Some((stem, kind)) = file.rsplit_once('.') else { continue };
        if !matches!(kind, "XA" | "STR") {
            continue;
        }
        jobs.push((
            file.clone(),
            Box::new(move || {
                let sectors = disc.sectors(lba, size)?;
                if kind == "STR" {
                    let path = format!("video/{stem}.mp4");
                    let scratch = std::env::temp_dir().join(format!("ok_ehrgeiz_{}_{stem}.mp4", std::process::id()));
                    save(&path, &audio::video(sectors, &scratch)?)?;
                    return Ok(vec![json!({"tab": "video", "group": "Movies", "name": stem, "file": path})]);
                }
                let group = if stem.starts_with("RPG") { "Quest mode" } else { "Fighting" };
                audio::music(&sectors)?
                    .into_iter()
                    .map(|(channel, ogg)| {
                        let name = format!("{stem}_{channel}");
                        let path = format!("music/{name}.ogg");
                        save(&path, &ogg)?;
                        Ok(json!({"tab": "music", "group": group, "name": name, "file": path}))
                    })
                    .collect()
            }),
        ));
    }

    ctx.log(&format!("Converting {} items", jobs.len()));
    let results: Vec<(&String, Result<Vec<Value>>)> = rayon::ThreadPoolBuilder::new()
        .num_threads(ctx.jobs)
        .build()?
        .install(|| jobs.par_iter().map(|(name, job)| (name, job())).collect());
    let (mut items, mut skipped) = (vec![], vec![]);
    for (name, r) in results {
        match r {
            Ok(v) => items.extend(v),
            Err(e) => {
                ctx.log(&format!("skipped {name}: {e:#}"));
                skipped.push(format!("{name}: {e:#}"))
            }
        }
    }
    // Effect pictures before effect meshes, most of which are plain helper shapes.
    items.sort_by_key(|i| i["tab"] == "vfx" && i["file"].as_str().is_some_and(|f| f.ends_with(".glb")));
    let mut pending = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
    let mut seen = HashSet::new();
    let mut unique = vec![];
    for mut i in items {
        let file = i["file"].as_str().unwrap_or_default().to_string();
        if let Some(d) = pending.remove(&file) {
            if seen.contains(&d) {
                continue;
            }
            save(&file, &d)?;
            seen.insert(d);
        }
        i["bytes"] = json!(ctx.out.size(&file)?);
        unique.push(i);
    }
    for t in ["models", "arenas", "music", "sfx", "vfx", "images", "video"] {
        ctx.log(&format!("{t:8} {}", unique.iter().filter(|i| i["tab"] == t).count()));
    }
    save("manifest.json", &serde_json::to_vec(&json!({"items": unique, "skipped": skipped}))?)?;
    for (name, d) in VIEWER {
        save(name, d)?;
    }
    ctx.log(&format!("Done, {} skipped", skipped.len()));
    Ok(())
}

macro_rules! viewer { ($($f:literal),*) => { &[$(($f, include_bytes!(concat!("../viewer/", $f)))),*] } }
const VIEWER: &[(&str, &[u8])] = viewer![
    "index.html",
    "vendor/three.module.js",
    "vendor/three.core.js",
    "vendor/loaders/GLTFLoader.js",
    "vendor/controls/OrbitControls.js",
    "vendor/utils/BufferGeometryUtils.js",
    "vendor/utils/SkeletonUtils.js",
    "vendor/THREE-LICENSE"
];

fn slug(s: &str) -> String {
    s.to_lowercase().replace(' ', "_")
}

/// The files of the fighting mode that are searched for pictures: the others are models, motions and sounds.
fn fight_bundle(i: usize) -> bool {
    !matches!(i, 120..=369 | 379..=406 | 466..=499)
}

fn sound_path(set: &str, bank: usize, s: &audio::Sound) -> String {
    format!("sfx/{set}_{:02}/{:02}_{:03}_{}.wav", bank + 1, s.program, s.note, s.rate)
}

/// Which entry of the table of arena animations an arena number has.
const ARENA_SLOTS: u32 = 0x800e_a9e4;

fn arena(exe: &Exe, all: &[Vec<u8>], id: usize, f: usize) -> Result<Option<Vec<u8>>> {
    let mut v = Vram::new();
    v.live = vram::live(&all[333], exe.at(ARENA_SLOTS)[id].into())?;
    // Arena 334 borrows textures from the common set.
    if f == 334 {
        load_tims(&all[367], &mut v)?;
    }
    load_tims(&all[f], &mut v)?;
    let objects: Vec<_> =
        sections(&all[f])?.into_iter().enumerate().map(|(i, d)| (format!("object{i:02}"), d)).collect();
    scene::glb(&objects, &v, false)
}

fn load_tims(d: &[u8], v: &mut Vram) -> Result<()> {
    let mut o = 0;
    while o + 20 <= d.len() {
        match vram::Tim::parse(&d[o..]) {
            Some(t) => {
                v.load_tim(&t)?;
                o += t.size.next_multiple_of(4)
            }
            None => o += 4,
        }
    }
    Ok(())
}

fn fighter_motions<'a>(
    file: &[u8],
    overflow: Option<&dyn Fn(usize) -> Option<&'a [u8]>>,
    t: &motion::Tables,
    name: &str,
    keep: &dyn Fn(&str) -> bool,
) -> Result<Vec<(String, motion::Motion)>> {
    motion::bank(file)?
        .into_iter()
        .enumerate()
        .map(|(i, d)| (i, format!("{name} {i:03}"), d))
        .filter(|(_, name, d)| !d.is_empty() && keep(name))
        .map(|(i, name, d)| Ok((name, motion::decode(d, overflow.and_then(|o| o(i)), t)?.0)))
        .collect()
}

fn shared_motions(
    all: &[Vec<u8>],
    t: &motion::Tables,
    keep: &dyn Fn(&str) -> bool,
) -> Result<Vec<(String, motion::Motion)>> {
    let overflow = |i: usize| {
        (4 + i * 4 + 4 <= all[331].len()).then(|| u32le(&all[331], 4 + i * 4) as usize).and_then(|o| all[332].get(o..))
    };
    fighter_motions(&all[293], Some(&overflow), t, "Shared", keep)
}
