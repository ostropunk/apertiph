//! The command line, and the requests it and D-Bus make of the running Snaps.

use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};

use crate::library::bring::{How, Plan};

#[derive(Parser, Debug)]
#[command(
    name = "snaps",
    version,
    about = "View and organise pictures",
    args_conflicts_with_subcommands = true,
    after_help = "With files or folders: shows them in the running window, or starts one."
)]
pub struct Cli {
    /// Pictures or folders to show.
    pub paths: Vec<PathBuf>,
    /// Show this album's pictures in the grid.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["paths", "folder"])]
    pub album: Option<String>,
    /// Show this library folder in the grid.
    #[arg(long, value_name = "PATH", conflicts_with = "paths")]
    pub folder: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Put pictures into an album (made if it doesn't exist), without opening a window.
    ///
    /// An album holds only pictures from the library. One from outside it is copied or moved
    /// into a library folder (the album remembers which), or its folder is added to the library;
    /// without --copy, --move or --add-folder Snaps asks. With --choose and no name, Snaps asks
    /// which album, in its window.
    AddToAlbum {
        /// The album's name (with --choose: none, only pictures).
        name: PathBuf,
        /// The pictures.
        #[arg(required_unless_present = "choose")]
        files: Vec<PathBuf>,
        /// Ask which album, in Snaps' window.
        #[arg(long)]
        choose: bool,
        #[command(flatten)]
        how: HowArgs,
        /// The library folder to copy or move into (remembered for the album).
        #[arg(long, value_name = "FOLDER")]
        to: Option<PathBuf>,
    },
    /// Write what only the library knows (ratings, favourites, tags, albums) to a TOML file.
    Export {
        /// The file to write.
        file: PathBuf,
    },
    /// Add the marks in a file made by `snaps export` to the library (nothing is taken away).
    Import {
        /// The file to read.
        file: PathBuf,
    },
    /// Show pictures one after another, in full screen.
    Slideshow {
        /// A folder or pictures (default: what the window shows, else all pictures).
        #[arg(conflicts_with = "album")]
        paths: Vec<PathBuf>,
        /// An album instead.
        #[arg(long, value_name = "NAME")]
        album: Option<String>,
        /// Seconds per picture (default: the last one chosen in Snaps, else 5).
        #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u32).range(1..=3600))]
        interval: Option<u32>,
    },
}

#[derive(Args, Debug)]
#[group(multiple = false)]
pub struct HowArgs {
    /// Copy pictures from outside the library into a library folder.
    #[arg(long)]
    pub copy: bool,
    /// Move pictures from outside the library into a library folder.
    #[arg(long = "move")]
    pub move_: bool,
    /// Add the folders of pictures from outside the library to the library.
    #[arg(long)]
    pub add_folder: bool,
}

impl HowArgs {
    fn how(&self) -> Option<How> {
        match (self.copy, self.move_, self.add_folder) {
            (true, _, _) => Some(How::Copy),
            (_, true, _) => Some(How::Move),
            (_, _, true) => Some(How::AddFolder),
            _ => None,
        }
    }
}

/// What to show in a slideshow.
#[derive(Clone, Debug, PartialEq)]
pub enum Show {
    /// What the window shows now (the grid's view, or the viewer's list), else all pictures.
    Current,
    Paths(Vec<PathBuf>),
    Album(String),
}

/// One thing asked of the running Snaps, from the command line or D-Bus.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Just bring the window up.
    Present,
    Open(Vec<PathBuf>),
    ShowAlbum(String),
    ShowFolder(PathBuf),
    AddToAlbum(PlanArgs),
    Slideshow(Show, Option<u32>),
    /// Write the library's marks to a file / add a file's marks to the library.
    Export(PathBuf),
    Import(PathBuf),
}

/// [`Plan`] as asked (PartialEq for the tests).
#[derive(Clone, Debug, PartialEq)]
pub struct PlanArgs {
    /// "": ask which album.
    pub album: String,
    pub files: Vec<PathBuf>,
    pub how: Option<How>,
    pub to: Option<PathBuf>,
}

impl PlanArgs {
    pub fn plan(&self) -> Plan {
        Plan { album: self.album.clone(), files: self.files.clone(), how: self.how, to: self.to.clone() }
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
            Some(Command::AddToAlbum { name, files, choose, how, to }) => Request::AddToAlbum(PlanArgs {
                // With --choose the first is a picture too, and the album "" (asked for).
                album: if choose { String::new() } else { name.to_string_lossy().into_owned() },
                files: abs(if choose { std::iter::once(name).chain(files).collect() } else { files }),
                how: how.how(),
                to: to.map(|t| absolute(cwd, &t)),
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
            std::iter::once("snaps").chain(line.split_whitespace()).map(String::from).collect();
        parse(&args, Path::new("/home/u")).unwrap()
    }

    fn fails(line: &str) -> bool {
        let args: Vec<String> =
            std::iter::once("snaps").chain(line.split_whitespace()).map(String::from).collect();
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
            req("add-to-album Shots s.png --copy --to Pics/shots"),
            Request::AddToAlbum(PlanArgs {
                album: "Shots".into(),
                files: vec![p("/home/u/s.png")],
                how: Some(How::Copy),
                to: Some(p("/home/u/Pics/shots")),
            })
        );
        assert!(matches!(req("add-to-album A s.png"), Request::AddToAlbum(PlanArgs { how: None, .. })));
        assert!(matches!(
            req("add-to-album A s.png --add-folder"),
            Request::AddToAlbum(PlanArgs { how: Some(How::AddFolder), .. })
        ));
        assert_eq!(
            req("add-to-album --choose s.png t.png --move"),
            Request::AddToAlbum(PlanArgs {
                album: String::new(),
                files: vec![p("/home/u/s.png"), p("/home/u/t.png")],
                how: Some(How::Move),
                to: None,
            })
        );
        assert!(matches!(
            req("add-to-album --choose s.png"),
            Request::AddToAlbum(PlanArgs { ref album, ref files, .. }) if album.is_empty() && files.len() == 1
        ));
        assert!(fails("add-to-album A"));
        // As a bar sends it: the path after "--" (a name starting with "-" stays a path).
        assert!(matches!(
            req("add-to-album --choose --move -- -odd.png"),
            Request::AddToAlbum(PlanArgs { ref album, ref files, how: Some(How::Move), .. })
                if album.is_empty() && files == &[p("/home/u/-odd.png")]
        ));
        assert!(fails("add-to-album --choose"));
        assert!(fails("add-to-album A s.png --copy --move"));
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
