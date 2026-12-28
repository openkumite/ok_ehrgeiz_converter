//! `ehrgeiz_convert DISC [OUTDIR] [--jobs N]`: the whole conversion, with the viewer.
//! `ehrgeiz_convert serve [OUTDIR] [PORT]`: the viewer on a local web server.

use anyhow::{Context, Result, bail};
use ok_converter_common::{
    disc::Disc,
    io::{Ctx, StdFs, jobs_from, print_line},
};
use std::path::Path;

const OUT: &str = "assets_ehrgeiz";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let jobs = jobs_from(args);
    let mut args = args.to_vec();
    if let Some(i) = args.iter().position(|a| a == "--jobs") {
        args.drain(i..(i + 2).min(args.len()));
    }
    let out = args.get(1).map_or(OUT, String::as_str);
    match args.first().map(String::as_str) {
        Some("serve") => {
            let port = args.get(2).map_or(Ok(8080), |p| p.parse()).context("the port must be a number")?;
            ok_ehrgeiz_converter::serve::run(Path::new(out), port)
        }
        Some(disc) if !disc.starts_with('-') && args.len() <= 2 => {
            let disc = Disc::open_path(Path::new(disc))?;
            print_line(&disc.summary());
            ok_ehrgeiz_converter::convert(&Ctx { out: &StdFs(out.into()), log: &print_line, jobs }, disc.data()?)?;
            print_line(&format!("See it: ehrgeiz_convert serve {out}"));
            Ok(())
        }
        _ => bail!("usage: ehrgeiz_convert DISC [OUTDIR] [--jobs N] | ehrgeiz_convert serve [OUTDIR] [PORT]"),
    }
}
