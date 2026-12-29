//! What a game needs from the disc, without ffmpeg, the viewer and the parts nobody asked for: docs/converter.md.
use crate::*;
use ok_converter_common::psx::flac;

/// What to keep.
pub struct Wanted<'a> {
    /// A motion of a fighter: the game's character number (0-17) and the clip's name, such as "Move 012", "Extra 001"
    /// or "Shared 006".
    pub clip: &'a (dyn Fn(usize, &str) -> bool + Sync),
    /// A file, by its path: the fighters, the arenas, `music/NAME_CHANNEL.flac`, and the sounds of the fighting mode,
    /// the pictures of that mode and the title, and `images/portrait_NN.png` by character number.
    pub file: &'a (dyn Fn(&str) -> bool + Sync),
}

/// Writes the wanted files into `ctx.out`: the fighters with their own and the shared motions on their own skeletons.
/// Unlike [`convert`], anything that cannot be converted is an error. An image without whole sectors has no music.
pub fn pack(ctx: &Ctx, data: &dyn DiscFile, want: &Wanted) -> Result<()> {
    let disc = Files::open(data)?;
    let exe = &Exe::new(disc.read("EZ00.EXE")?)?;
    let bin = &disc.read("ALLBIN.BIN")?;
    let all = &archive(exe, 0x800e_5b98, 576, bin)?;
    // The title's archive has no known table: these are the sectors where its fonts and panels begin.
    let top_bin = &disc.read("TOPBIN.BIN")?;
    let top = [154, 171, 340, 347, 408, 475].map(|i| ("title", i, top_bin.get(i * 2048..).unwrap_or_default()));
    let tables = &motion::Tables::new(exe);
    let disc = &disc;
    type Job<'a> = (String, Box<dyn Fn() -> Result<()> + Send + Sync + 'a>);
    let mut jobs: Vec<Job> = vec![];

    for (c, name) in FIGHTERS.iter().enumerate() {
        for costume in 0..2 {
            let path = format!("models/fighters/{c:02}_{}_{}.glb", slug(name), costume + 1);
            if !(want.file)(&path) {
                continue;
            }
            jobs.push((
                path.clone(),
                Box::new(move || {
                    let bank = u16le(exe.at(MOTION_BANKS), c * 4 + 2) as usize & 0x3fff;
                    let file = u16le(exe.at(COSTUMES), (c * 8 + costume * 4 + 1) * 2) as usize & 0x3fff;
                    let keep = |clip: &str| (want.clip)(c, clip);
                    let mut motions = fighter_motions(&all[bank], None, tables, "Move", &keep)?;
                    motions.extend(fighter_motions(&all[312 + c], None, tables, "Extra", &keep)?);
                    motions.extend(shared_motions(all, tables, &keep)?);
                    ctx.out.write(&path, &fighter::glb(exe, c, &all[file], &motions)?)
                }),
            ));
        }
    }
    for (list, suffix) in [(ARENA_FILES, ""), (ARENA_FILES + 23 * 4, "b")] {
        for id in 0..23 {
            let path = format!("arenas/arena_{id:02}{suffix}.glb");
            let f = u32le(exe.at(list), id * 4) as usize;
            if (334..370).contains(&f) && (want.file)(&path) {
                jobs.push((
                    path.clone(),
                    Box::new(move || ctx.out.write(&path, &arena(exe, all, id, f)?.context("the arena is empty")?)),
                ));
            }
        }
    }
    jobs.push((
        "sounds".into(),
        Box::new(move || {
            for (set, bin) in [("fight", bin), ("title", top_bin)] {
                for (n, (_, sounds)) in audio::banks(bin).into_iter().enumerate() {
                    for s in sounds? {
                        let path = sound_path(set, n, &s);
                        if (want.file)(&path) {
                            ctx.out.write(&path, &audio::wav(&s))?;
                        }
                    }
                }
            }
            Ok(())
        }),
    ));
    let bundles = all.iter().enumerate().filter(|(i, _)| fight_bundle(*i)).map(|(i, d)| ("fight", i, &d[..]));
    for (set, i, d) in bundles.chain(top) {
        jobs.push((
            format!("pictures of {set} file {i}"),
            Box::new(move || {
                let (mut v, mut found) = (Vram::new(), bundle::Found::default());
                bundle::walk(d, &format!("{set}_{i:03}"), &mut v, &mut found);
                for (name, image) in &found.images {
                    let path = format!("images/{name}.png");
                    if (want.file)(&path) {
                        ctx.out.write(&path, &image.png()?)?;
                    }
                }
                Ok(())
            }),
        ));
    }
    for c in 0..18 {
        let path = format!("images/portrait_{c:02}.png");
        if (want.file)(&path) {
            jobs.push((
                path.clone(),
                Box::new(move || ctx.out.write(&path, &bundle::portrait(exe, &all[514], c)?.image(0).png()?)),
            ));
        }
    }
    for (file, &(lba, size)) in disc.files.iter().filter(|_| data.whole_sectors()) {
        let Some(stem) = file.strip_suffix(".XA") else { continue };
        let path = move |channel: u8| format!("music/{stem}_{channel}.flac");
        if (0..32).any(|c| (want.file)(&path(c))) {
            jobs.push((
                file.clone(),
                Box::new(move || {
                    for (channel, sectors) in audio::channels(&disc.sectors(lba, size)?)? {
                        if (want.file)(&path(channel))
                            && let Some(pcm) = audio::track(&sectors)?
                        {
                            ctx.out.write(&path(channel), &flac(&pcm)?)?;
                        }
                    }
                    Ok(())
                }),
            ));
        }
    }

    ctx.log(&format!("Converting {} items", jobs.len()));
    let run = |(name, job): &Job| job().with_context(|| name.clone());
    // One thread is run inline: WASI has no others.
    if ctx.jobs <= 1 {
        return jobs.iter().try_for_each(run);
    }
    rayon::ThreadPoolBuilder::new().num_threads(ctx.jobs).build()?.install(|| jobs.par_iter().try_for_each(run))
}
