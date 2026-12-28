//! A small local file server for the viewer. Byte ranges are needed for seeking in video and audio.
use anyhow::{Context, Result};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
};

pub fn run(root: &Path, port: u16) -> Result<()> {
    let root = root.canonicalize().with_context(|| format!("cannot open {}", root.display()))?;
    // Only this computer can connect.
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("port {port} is not available"))?;
    println!("Viewer: http://127.0.0.1:{port}/  (Ctrl+C to stop)");
    for s in listener.incoming().flatten() {
        let root = root.clone();
        std::thread::spawn(move || {
            let _ = answer(s, &root);
        });
    }
    Ok(())
}

fn local(root: &Path, url: &str) -> Option<PathBuf> {
    let url = url.split(['?', '#']).next()?.trim_start_matches('/');
    let path = Path::new(if url.is_empty() { "index.html" } else { url });
    path.components().all(|c| matches!(c, Component::Normal(_))).then(|| root.join(path)).filter(|p| p.is_file())
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` as a half-open range.
fn range(h: &str, len: u64) -> Option<(u64, u64)> {
    let (a, b) = h.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (a, b) = if a.is_empty() {
        (len.saturating_sub(b.parse().ok()?), len)
    } else {
        (a.parse().ok()?, if b.is_empty() { len } else { b.parse::<u64>().ok()?.saturating_add(1).min(len) })
    };
    (a < b).then_some((a, b))
}

fn answer(s: TcpStream, root: &Path) -> Result<()> {
    s.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut out = s.try_clone()?;
    let mut lines = BufReader::new(s.take(16384)).lines();
    let first = lines.next().context("empty request")??;
    let mut wanted = None;
    for l in lines {
        let l = l?;
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.eq_ignore_ascii_case("range")
        {
            wanted = Some(v.to_string());
        }
    }
    let mut words = first.split(' ');
    let (method, url) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let Some(path) = local(root, url).filter(|_| matches!(method, "GET" | "HEAD")) else {
        out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    };
    let mut f = File::open(&path)?;
    let len = f.metadata()?.len();
    let part = wanted.and_then(|h| range(&h, len));
    let (a, b) = part.unwrap_or((0, len));
    let kind = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "glb" => "model/gltf-binary",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    };
    let status = if part.is_some() {
        format!("206 Partial Content\r\nContent-Range: bytes {a}-{}/{len}", b - 1)
    } else {
        "200 OK".into()
    };
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        b - a
    )?;
    if method == "GET" {
        f.seek(SeekFrom::Start(a))?;
        std::io::copy(&mut f.take(b - a), &mut out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stays_inside_the_folder_and_reads_ranges() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(local(&root, "/main.rs?x").is_some());
        for bad in ["/../Cargo.toml", "//etc/passwd/..", "/none"] {
            assert!(local(&root, bad).is_none(), "{bad}");
        }
        assert_eq!(
            (range("bytes=2-3", 9), range("bytes=5-", 9), range("bytes=-2", 9), range("bytes=9-", 9)),
            (Some((2, 4)), Some((5, 9)), Some((7, 9)), None)
        );
    }
}
