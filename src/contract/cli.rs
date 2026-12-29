//! The command line, and the requests it and D-Bus make of the running Apertiph.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};

use crate::library::add_to_album::{AlbumChoice, Plan};

// Every help text is a key in the language files (cli.…).
#[derive(Parser, Debug)]
#[command(
    name = "apertiph",
    version,
    about = t!("cli.about"),
    args_conflicts_with_subcommands = true,
    after_help = t!("cli.after_help")
)]
pub struct Cli {
    #[arg(help = t!("cli.paths"))]
    pub paths: Vec<PathBuf>,
    #[arg(long, value_name = "NAME", conflicts_with_all = ["paths", "folder"], help = t!("cli.album"))]
    pub album: Option<String>,
    #[arg(long, value_name = "PATH", conflicts_with = "paths", help = t!("cli.folder"))]
    pub folder: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    #[command(about = t!("cli.add_to_album"), long_about = t!("cli.add_to_album_long"))]
    AddToAlbum {
        #[arg(help = t!("cli.add_to_album_name"))]
        name: PathBuf,
        #[arg(required_unless_present = "choose", help = t!("cli.add_to_album_files"))]
        files: Vec<PathBuf>,
        #[arg(long, help = t!("cli.add_to_album_choose"))]
        choose: bool,
        /// What a bar made for an earlier Apertiph gives. Nothing is moved: it means nothing.
        #[arg(long = "move", hide = true)]
        _move: bool,
    },
    #[command(about = t!("cli.export"))]
    Export {
        #[arg(help = t!("cli.export_file"))]
        file: PathBuf,
    },
    #[command(about = t!("cli.import"))]
    Import {
        #[arg(help = t!("cli.import_file"))]
        file: PathBuf,
    },
    #[command(about = t!("cli.backups"))]
    Backups,
    #[command(about = t!("cli.restore"))]
    Restore {
        #[arg(value_name = "BACKUP", help = t!("cli.restore_name"))]
        name: String,
    },
    #[command(about = t!("cli.slideshow"))]
    Slideshow {
        #[arg(conflicts_with = "album", help = t!("cli.slideshow_paths"))]
        paths: Vec<PathBuf>,
        #[arg(long, value_name = "NAME", help = t!("cli.slideshow_album"))]
        album: Option<String>,
        #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u32).range(1..=3600), help = t!("cli.slideshow_interval"))]
        interval: Option<u32>,
    },
}

/// What to show in a slideshow.
#[derive(Clone, Debug, PartialEq)]
pub enum Show {
    /// What the window shows now (the grid's view, or the viewer's list), else all pictures.
    Current,
    Paths(Vec<PathBuf>),
    Album(String),
}

/// One thing asked of the running Apertiph, from the command line or D-Bus.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Just bring the window up.
    Present,
    Open(Vec<PathBuf>),
    ShowAlbum(String),
    ShowFolder(PathBuf),
    AddToAlbum(Plan),
    Slideshow(Show, Option<u32>),
    /// Write the library's marks to a file / add a file's marks to the library.
    Export(PathBuf),
    Import(PathBuf),
    ListBackups,
    /// Go back to the backup of the library with this name.
    Restore(String),
}

impl Request {
    /// Whether it is about what a window shows, and not a command that only answers in the terminal.
    pub fn opens_window(&self) -> bool {
        use Request::*;
        matches!(self, Present | Open(_) | ShowAlbum(_) | ShowFolder(_) | Slideshow(..))
    }
}

fn absolute(cwd: &Path, p: &Path) -> PathBuf {
    // A file manager or .desktop launcher may hand over file:// links.
    let p = match p.to_str().filter(|s| s.starts_with("file://")) {
        Some(uri) => gtk::glib::filename_from_uri(uri).map(|(p, _)| p).unwrap_or_else(|_| p.to_path_buf()),
        None => p.to_path_buf(),
    };
    let p = if p.is_absolute() { p } else { cwd.join(p) };
    // Tidy "." and ".." without touching links (the file may not exist; then it says so later).
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

impl Cli {
    /// The request, with paths made absolute from `cwd` (where the command was typed).
    pub fn request(self, cwd: &Path) -> Request {
        let abs = |v: Vec<PathBuf>| v.iter().map(|p| absolute(cwd, p)).collect::<Vec<_>>();
        match self.command {
            Some(Command::AddToAlbum { name, files, choose, _move }) => Request::AddToAlbum(Plan {
                // With --choose the first is a picture too, and the album is asked for.
                album: if choose { AlbumChoice::Ask } else { (&*name.to_string_lossy()).into() },
                files: abs(if choose { std::iter::once(name).chain(files).collect() } else { files }),
            }),
            Some(Command::Slideshow { paths, album, interval }) => {
                let show = match (album, paths.is_empty()) {
                    (Some(a), _) => Show::Album(a),
                    (None, false) => Show::Paths(abs(paths)),
                    (None, true) => Show::Current,
                };
                Request::Slideshow(show, interval)
            }
            Some(Command::Export { file }) => Request::Export(absolute(cwd, &file)),
            Some(Command::Import { file }) => Request::Import(absolute(cwd, &file)),
            Some(Command::Backups) => Request::ListBackups,
            Some(Command::Restore { name }) => Request::Restore(name),
            None => match (self.album, self.folder) {
                (Some(a), _) => Request::ShowAlbum(a),
                (None, Some(f)) => Request::ShowFolder(absolute(cwd, &f)),
                (None, None) if self.paths.is_empty() => Request::Present,
                (None, None) => Request::Open(abs(self.paths)),
            },
        }
    }
}

/// Parses `args` (the first is the program). Err: clap's message (help and version too).
pub fn parse(args: &[String], cwd: &Path) -> Result<Request, clap::Error> {
    Cli::try_parse_from(args).map(|cli| cli.request(cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(line: &str) -> Request {
        let args: Vec<String> =
            std::iter::once("apertiph").chain(line.split_whitespace()).map(String::from).collect();
        parse(&args, Path::new("/home/u")).unwrap()
    }

    fn fails(line: &str) -> bool {
        let args: Vec<String> =
            std::iter::once("apertiph").chain(line.split_whitespace()).map(String::from).collect();
        parse(&args, Path::new("/home/u")).is_err()
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn open_and_show() {
        assert_eq!(req(""), Request::Present);
        assert_eq!(req("a.jpg ../b /c"), Request::Open(vec![p("/home/u/a.jpg"), p("/home/b"), p("/c")]));
        assert_eq!(req("file:///x/a%20b.png"), Request::Open(vec![p("/x/a b.png")]));
        assert_eq!(req("--album Trip"), Request::ShowAlbum("Trip".into()));
        assert_eq!(req("--folder ./Pics"), Request::ShowFolder(p("/home/u/Pics")));
        assert!(fails("--album A b.jpg"));
        assert!(fails("--album A --folder B"));
    }

    #[test]
    fn add_to_album() {
        assert_eq!(
            req("add-to-album Shots s.png"),
            Request::AddToAlbum(Plan { album: "Shots".into(), files: vec![p("/home/u/s.png")] })
        );
        assert_eq!(
            req("add-to-album --choose s.png t.png"),
            Request::AddToAlbum(Plan {
                album: AlbumChoice::Ask,
                files: vec![p("/home/u/s.png"), p("/home/u/t.png")],
            })
        );
        assert!(fails("add-to-album A"));
        for gone in ["--copy", "--add-folder", "--to Pics"] {
            assert!(fails(&format!("add-to-album A s.png {gone}")), "{gone}");
        }
        // As the bar sends it: the path after "--" (a name starting with "-" stays a path), and
        // --move, which means nothing any more.
        assert_eq!(
            req("add-to-album --choose --move -- -odd.png"),
            Request::AddToAlbum(Plan { album: AlbumChoice::Ask, files: vec![p("/home/u/-odd.png")] })
        );
        assert!(fails("add-to-album --choose"));
    }

    #[test]
    fn backups() {
        assert_eq!(req("backups"), Request::ListBackups);
        assert_eq!(req("restore latest"), Request::Restore("latest".into()));
        assert!(fails("restore") && fails("restore a b") && fails("backups a"));
    }

    #[test]
    fn slideshow() {
        assert_eq!(req("slideshow"), Request::Slideshow(Show::Current, None));
        assert_eq!(
            req("slideshow Pics --interval 3"),
            Request::Slideshow(Show::Paths(vec![p("/home/u/Pics")]), Some(3))
        );
        assert_eq!(req("slideshow --album Trip"), Request::Slideshow(Show::Album("Trip".into()), None));
        assert!(fails("slideshow --interval 0"));
        assert!(fails("slideshow Pics --album Trip"));
    }
}
