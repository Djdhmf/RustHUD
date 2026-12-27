//! Finds newer versions on GitHub, and puts them in place of the running file.
//!
//! Nothing is sent except the request itself. GitHub answers the address of the latest release with
//! a redirect that names its version, so there is no API to ask and nothing to interpret.

use crate::net::{Answer, Host};
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

const REPOSITORY: &str = "/Djdhmf/RustHUD";
/// Far more than the program takes.
const LARGEST: usize = 64 << 20;

/// Three numbers, and a fourth for test versions such as "0.2.0-beta.1", which come before the
/// finished one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3], u32);

const FINISHED: u32 = u32::MAX;

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let (numbers, test) = match text.split_once('-') {
            Some((numbers, test)) => (numbers, test.strip_prefix("beta.")?.parse().ok()?),
            None => (text, FINISHED),
        };
        let mut parts = numbers.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            if digits { part.parse::<u32>().ok() } else { None }
        });
        let version = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Self(version, test))
    }

    /// The version of this program.
    pub fn own() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self([0; 3], 0))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self([major, minor, patch], test) = self;
        write!(f, "{major}.{minor}.{patch}")?;
        if *test == FINISHED { Ok(()) } else { write!(f, "-beta.{test}") }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Problem {
    #[error("no connection: {0}")]
    Connection(#[from] windows::core::Error),
    #[error("the server answered with code {0}")]
    Refused(u32),
    #[error("the answer made no sense")]
    Nonsense,
    #[error("the download is damaged")]
    Damaged,
}

/// Where releases come from.
pub struct Source(Host);

impl Source {
    pub fn github() -> Self {
        Self(Host { name: "github.com".into(), port: 443, secure: true })
    }

    /// The version of the latest release.
    pub fn latest(&self) -> Result<Version, Problem> {
        let answer = self.0.get(&format!("{REPOSITORY}/releases/latest"), false, 0)?;
        let to = match answer {
            Answer { code: 301 | 302 | 307 | 308, to: Some(to), .. } => to,
            Answer { code, .. } => return Err(Problem::Refused(code)),
        };
        let (_, version) = to.rsplit_once("/releases/tag/v").ok_or(Problem::Nonsense)?;
        Version::parse(version).ok_or(Problem::Nonsense)
    }

    /// The program of a release, compared with the checksum published beside it.
    pub fn download(&self, version: Version) -> Result<Vec<u8>, Problem> {
        let get = |name: &str| {
            let path = format!("{REPOSITORY}/releases/download/v{version}/{name}");
            match self.0.get(&path, true, LARGEST)? {
                Answer { code: 200, body, .. } => Ok(body),
                Answer { code, .. } => Err(Problem::Refused(code)),
            }
        };
        let sum = get("rusthud.exe.sha256")?;
        let sum = sum.get(..64).and_then(|sum| std::str::from_utf8(sum).ok());
        let sum = sum.ok_or(Problem::Nonsense)?;
        let program = get("rusthud.exe")?;
        if !program.starts_with(b"MZ") || !sha256(&program).eq_ignore_ascii_case(sum) {
            return Err(Problem::Damaged);
        }
        Ok(program)
    }
}

fn sha256(data: &[u8]) -> String {
    let mut hash = [0; 32];
    // An error leaves zeros, which match no checksum.
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn beside(exe: &Path, end: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(end);
    exe.with_file_name(name)
}

/// Puts a new program in place of a file that may be running. Windows lets a running program be
/// renamed, but not overwritten.
pub fn put(exe: &Path, program: &[u8]) -> io::Result<()> {
    let (new, old) = (beside(exe, ".new"), beside(exe, ".old"));
    let swapped = fs::write(&new, program).and_then(|()| {
        if old.exists() {
            fs::remove_file(&old)?;
        }
        fs::rename(exe, &old)
    });
    if let Err(error) = swapped.and_then(|()| {
        fs::rename(&new, exe).inspect_err(|_| {
            let _ = fs::rename(&old, exe);
        })
    }) {
        let _ = fs::remove_file(&new);
        return Err(error);
    }
    Ok(())
}

/// Takes the program from before `put` back, for when the new one does not start.
pub fn undo(exe: &Path) -> io::Result<()> {
    let old = beside(exe, ".old");
    if !old.exists() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let _ = fs::remove_file(exe);
    fs::rename(old, exe)
}

/// Removes what an update left behind.
pub fn tidy(exe: &Path) {
    for end in [".old", ".new"] {
        let _ = fs::remove_file(beside(exe, end));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    /// Answers each address with a code, a target and a body. Everything else is not found.
    fn server(pages: Vec<(String, u32, String, Vec<u8>)>) -> Source {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
                let path = first.split(' ').nth(1).unwrap();
                let none = (String::new(), 404, String::new(), vec![]);
                let (_, code, to, body) = pages.iter().find(|page| page.0 == path).unwrap_or(&none);
                let to = if to.is_empty() { String::new() } else { format!("Location: {to}\r\n") };
                let len = body.len();
                let head =
                    format!("HTTP/1.1 {code} X\r\n{to}Content-Length: {len}\r\nConnection: close");
                let _ = stream.write_all(format!("{head}\r\n\r\n").as_bytes());
                let _ = stream.write_all(body);
            }
        });
        Source(Host { name: "127.0.0.1".into(), port, secure: false })
    }

    fn latest(code: u32, to: &str) -> Source {
        server(vec![(format!("{REPOSITORY}/releases/latest"), code, to.into(), vec![])])
    }

    fn release(program: &[u8], sum: &str) -> Source {
        let path = |name| format!("{REPOSITORY}/releases/download/v0.2.0/{name}");
        server(vec![
            // The real one forwards to another server.
            (path("rusthud.exe"), 302, "/stored".into(), vec![]),
            ("/stored".into(), 200, String::new(), program.into()),
            (path("rusthud.exe.sha256"), 200, String::new(), sum.into()),
        ])
    }

    const V020: Version = Version([0, 2, 0], FINISHED);

    #[test]
    fn versions_are_ordered_and_nonsense_is_none() {
        let v = |text| Version::parse(text).unwrap();
        assert!(v("0.1.1") < v("0.2.0-beta.1") && v("0.2.0-beta.1") < v("0.2.0-beta.2"));
        assert!(v("0.2.0-beta.9") < v("0.2.0") && v("0.9.9") < v("0.10.0"));
        for text in ["0.1.1", "0.2.0-beta.1", "12.0.3"] {
            assert_eq!(v(text).to_string(), text);
        }
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "1.2.+3", "1.2.3-rc", "1.2.3/../x"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_ne!(Version::own(), Version([0; 3], 0));
    }

    #[test]
    fn the_latest_version_is_read_from_the_redirect() {
        let to = "https://github.com/Djdhmf/RustHUD/releases/tag/v0.2.0";
        assert_eq!(latest(302, to).latest().unwrap(), V020);
        let without_any = "https://github.com/Djdhmf/RustHUD/releases";
        assert!(matches!(latest(302, without_any).latest(), Err(Problem::Nonsense)));
        assert!(matches!(latest(500, "").latest(), Err(Problem::Refused(500))));
        assert!(matches!(server(vec![]).latest(), Err(Problem::Refused(404))));
    }

    #[test]
    fn a_download_must_match_its_checksum() {
        let program: Vec<u8> = b"MZ".iter().copied().chain((0..300_000).map(|i| i as u8)).collect();
        let sum = format!("{}  rusthud.exe\n", sha256(&program));
        assert_eq!(release(&program, &sum).download(V020).unwrap(), program);
        let cut = &program[..200_000];
        assert!(matches!(release(cut, &sum).download(V020), Err(Problem::Damaged)));
        assert!(matches!(release(&program, "short").download(V020), Err(Problem::Nonsense)));
        // A page instead of a program, even one with a matching checksum.
        let page = b"<html>";
        assert!(matches!(release(page, &sha256(page)).download(V020), Err(Problem::Damaged)));
        assert!(matches!(server(vec![]).download(V020), Err(Problem::Refused(404))));
    }

    #[test]
    fn checksums_are_the_usual_ones() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(sha256(b""), empty);
    }

    #[test]
    fn a_running_program_is_swapped_and_can_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("my rusthud (1).exe");
        let system = std::env::var_os("SystemRoot").unwrap();
        fs::copy(Path::new(&system).join(r"System32\ping.exe"), &exe).unwrap();
        let original = fs::read(&exe).unwrap();
        let mut running = std::process::Command::new(&exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(fs::write(&exe, "x").is_err(), "it is running");
        put(&exe, b"new").unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        undo(&exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), original);
        put(&exe, b"newer").unwrap();
        // The one before is still running, so a further update has to wait and changes nothing.
        assert!(put(&exe, b"newest").is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"newer");
        running.kill().unwrap();
        running.wait().unwrap();
        tidy(&exe);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(undo(&exe).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"newer");
    }

    #[test]
    #[ignore = "downloads the published version from GitHub"]
    fn live_the_published_version_can_be_fetched() {
        let version = Source::github().latest().unwrap();
        let program = Source::github().download(version).unwrap();
        println!("{version}, {} bytes, {}", program.len(), sha256(&program));
        assert!(version >= Version::parse("0.1.1").unwrap() && program.len() > 1_000_000);
    }
}
