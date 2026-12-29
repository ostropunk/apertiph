//! The command line, and the requests it and D-Bus make of the running Apertiph.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};

use crate::library::add_to_album::{AddToAlbumPlan, AlbumChoice};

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
    pub command: Option<CliCommand>,
}

#[derive(Subcommand, Debug)]
pub enum CliCommand {
    #[command(about = t!("cli.add_to_album"), long_about = t!("cli.add_to_album_long"))]
    AddToAlbum {
        #[arg(help = t!("cli.add_to_album_name"))]
        name: PathBuf,
        #[arg(required_unless_present = "choose", help = t!("cli.add_to_album_files"))]
        files: Vec<PathBuf>,
        #[arg(long, help = t!("cli.add_to_album_choose"))]
        choose: bool,
        /// Accepted because a bar made for an earlier Apertiph sends it. It does nothing: no file is moved.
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
pub enum SlideshowSource {
    /// What the window shows now (the grid's pictures, or the viewer's), or else all pictures.
    CurrentView,
    Paths(Vec<PathBuf>),
    Album(String),
}

/// One thing asked of the running Apertiph, from the command line or D-Bus.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Just bring the window up.
    PresentWindow,
    Open(Vec<PathBuf>),
    ShowAlbum(String),
    ShowFolder(PathBuf),
    AddToAlbum(AddToAlbumPlan),
    Slideshow(SlideshowSource, Option<u32>),
    /// Write the library's marks to a file. (`Import` adds a file's marks to the library.)
    Export(PathBuf),
    Import(PathBuf),
    ListBackups,
    /// Go back to the backup of the library with this name.
    Restore(String),
}

impl Request {
    /// Whether it is to show something in a window. The others only answer in the terminal.
    pub fn opens_window(&self) -> bool {
        use Request::*;
        matches!(self, PresentWindow | Open(_) | ShowAlbum(_) | ShowFolder(_) | Slideshow(..))
    }
}

fn absolute_path(cwd: &Path, path: &Path) -> PathBuf {
    // A file manager or .desktop launcher may hand over file:// links.
    let path = match path.to_str().filter(|text| text.starts_with("file://")) {
        Some(uri) => {
            glib::filename_from_uri(uri).map(|(path, _)| path).unwrap_or_else(|_| path.to_path_buf())
        }
        None => path.to_path_buf(),
    };
    let path = if path.is_absolute() { path } else { cwd.join(path) };
    // Tidy "." and ".." without touching links (the file may not exist; then it says so later).
    let mut tidy_path = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                tidy_path.pop();
            }
            component => tidy_path.push(component),
        }
    }
    tidy_path
}

impl Cli {
    /// The request, with paths made absolute from `cwd` (where the command was typed).
    pub fn into_request(self, cwd: &Path) -> Request {
        let absolute_paths =
            |paths: Vec<PathBuf>| paths.iter().map(|path| absolute_path(cwd, path)).collect::<Vec<_>>();
        match self.command {
            Some(CliCommand::AddToAlbum { name, files, choose, _move }) => {
                Request::AddToAlbum(AddToAlbumPlan {
                    // With --choose the first is a picture too, and the album is asked for.
                    album: if choose { AlbumChoice::AskUser } else { (&*name.to_string_lossy()).into() },
                    files: absolute_paths(if choose {
                        std::iter::once(name).chain(files).collect()
                    } else {
                        files
                    }),
                })
            }
            Some(CliCommand::Slideshow { paths, album, interval }) => {
                let source = match (album, paths.is_empty()) {
                    (Some(album), _) => SlideshowSource::Album(album),
                    (None, false) => SlideshowSource::Paths(absolute_paths(paths)),
                    (None, true) => SlideshowSource::CurrentView,
                };
                Request::Slideshow(source, interval)
            }
            Some(CliCommand::Export { file }) => Request::Export(absolute_path(cwd, &file)),
            Some(CliCommand::Import { file }) => Request::Import(absolute_path(cwd, &file)),
            Some(CliCommand::Backups) => Request::ListBackups,
            Some(CliCommand::Restore { name }) => Request::Restore(name),
            None => match (self.album, self.folder) {
                (Some(album), _) => Request::ShowAlbum(album),
                (None, Some(folder)) => Request::ShowFolder(absolute_path(cwd, &folder)),
                (None, None) if self.paths.is_empty() => Request::PresentWindow,
                (None, None) => Request::Open(absolute_paths(self.paths)),
            },
        }
    }
}

/// Parses `args` (the first is the program). Err: clap's message (help and version too).
pub fn parse(args: &[String], cwd: &Path) -> Result<Request, clap::Error> {
    Cli::try_parse_from(args).map(|cli| cli.into_request(cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Request {
        let args: Vec<String> =
            std::iter::once("apertiph").chain(line.split_whitespace()).map(String::from).collect();
        parse(&args, Path::new("/home/u")).unwrap()
    }

    fn fails_to_parse(line: &str) -> bool {
        let args: Vec<String> =
            std::iter::once("apertiph").chain(line.split_whitespace()).map(String::from).collect();
        parse(&args, Path::new("/home/u")).is_err()
    }

    fn path(text: &str) -> PathBuf {
        PathBuf::from(text)
    }

    #[test]
    fn open_and_show() {
        assert_eq!(parse_line(""), Request::PresentWindow);
        assert_eq!(
            parse_line("a.jpg ../b /c"),
            Request::Open(vec![path("/home/u/a.jpg"), path("/home/b"), path("/c")])
        );
        assert_eq!(parse_line("file:///x/a%20b.png"), Request::Open(vec![path("/x/a b.png")]));
        assert_eq!(parse_line("--album Trip"), Request::ShowAlbum("Trip".into()));
        assert_eq!(parse_line("--folder ./Pics"), Request::ShowFolder(path("/home/u/Pics")));
        assert!(fails_to_parse("--album A b.jpg"));
        assert!(fails_to_parse("--album A --folder B"));
    }

    #[test]
    fn add_to_album() {
        assert_eq!(
            parse_line("add-to-album Shots s.png"),
            Request::AddToAlbum(AddToAlbumPlan { album: "Shots".into(), files: vec![path("/home/u/s.png")] })
        );
        assert_eq!(
            parse_line("add-to-album --choose s.png t.png"),
            Request::AddToAlbum(AddToAlbumPlan {
                album: AlbumChoice::AskUser,
                files: vec![path("/home/u/s.png"), path("/home/u/t.png")],
            })
        );
        assert!(fails_to_parse("add-to-album A"));
        for removed_option in ["--copy", "--add-folder", "--to Pics"] {
            assert!(fails_to_parse(&format!("add-to-album A s.png {removed_option}")), "{removed_option}");
        }
        // As the bar sends it: the path after "--" (a name starting with "-" stays a path), and
        // --move, which means nothing any more.
        assert_eq!(
            parse_line("add-to-album --choose --move -- -odd.png"),
            Request::AddToAlbum(AddToAlbumPlan {
                album: AlbumChoice::AskUser,
                files: vec![path("/home/u/-odd.png")]
            })
        );
        assert!(fails_to_parse("add-to-album --choose"));
    }

    #[test]
    fn backups() {
        assert_eq!(parse_line("backups"), Request::ListBackups);
        assert_eq!(parse_line("restore latest"), Request::Restore("latest".into()));
        assert!(fails_to_parse("restore") && fails_to_parse("restore a b") && fails_to_parse("backups a"));
    }

    #[test]
    fn slideshow() {
        assert_eq!(parse_line("slideshow"), Request::Slideshow(SlideshowSource::CurrentView, None));
        assert_eq!(
            parse_line("slideshow Pics --interval 3"),
            Request::Slideshow(SlideshowSource::Paths(vec![path("/home/u/Pics")]), Some(3))
        );
        assert_eq!(
            parse_line("slideshow --album Trip"),
            Request::Slideshow(SlideshowSource::Album("Trip".into()), None)
        );
        assert!(fails_to_parse("slideshow --interval 0"));
        assert!(fails_to_parse("slideshow Pics --album Trip"));
    }
}
