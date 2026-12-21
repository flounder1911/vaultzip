//! Pure logic: no Win32 calls, fully unit-tested.

/// Extensions (lowercase, no dot) that count as archives.
pub const ARCHIVE_EXTS: [&str; 13] = [
    "vzip", "zip", "7z", "rar", "tar", "gz", "tgz", "zst", "tzst", "xz", "txz", "bz2", "tbz2",
];

/// Command lines longer than this (in UTF-16 units, conservatively chars) go through a list file.
pub const MAX_CMDLINE_CHARS: usize = 30_000;

/// Longest name shown inside a menu title before it is shortened with "...".
const MAX_NAME_CHARS: usize = 40;

/// One selected item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    pub is_dir: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    ExtractHere,
    ExtractToFolder,
    ExtractDialog,
    Inspect,
    CompressVzip,
    CompressDialog,
}

/// Subcommands in menu order.
pub const VERBS: [Verb; 6] = [
    Verb::ExtractHere,
    Verb::ExtractToFolder,
    Verb::ExtractDialog,
    Verb::Inspect,
    Verb::CompressVzip,
    Verb::CompressDialog,
];

impl Verb {
    /// The CLI verb passed to `vaultzip.exe context <verb>`.
    pub fn id(self) -> &'static str {
        match self {
            Verb::ExtractHere => "extract-here",
            Verb::ExtractToFolder => "extract-to-folder",
            Verb::ExtractDialog => "extract-dialog",
            Verb::Inspect => "inspect",
            Verb::CompressVzip => "compress-vzip",
            Verb::CompressDialog => "compress-dialog",
        }
    }

    pub fn is_archive_verb(self) -> bool {
        matches!(self, Verb::ExtractHere | Verb::ExtractToFolder | Verb::ExtractDialog | Verb::Inspect)
    }
}

/// Last path component, accepting both separators and trailing slashes.
pub fn file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(i) => trimmed.get(i + 1..).unwrap_or(trimmed),
        None => trimmed,
    }
}

/// Parent folder's name (for items at a drive root this is the drive, e.g. "C:").
pub fn parent_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(i) => file_name(trimmed.get(..i).unwrap_or("")),
        None => "",
    }
}

fn ext_of(name: &str) -> Option<String> {
    let i = name.rfind('.')?;
    if i == 0 {
        return None;
    }
    Some(name.get(i + 1..)?.to_ascii_lowercase())
}

pub fn is_archive_name(name: &str) -> bool {
    match ext_of(name) {
        Some(e) => ARCHIVE_EXTS.contains(&e.as_str()),
        None => false,
    }
}

pub fn is_archive(item: &Item) -> bool {
    !item.is_dir && is_archive_name(file_name(&item.path))
}

/// Name without its archive extension; `a.tar.gz` -> `a`, `a.vzip` -> `a`.
pub fn archive_stem(name: &str) -> String {
    let mut n = name;
    if is_archive_name(n) {
        if let Some(i) = n.rfind('.') {
            n = n.get(..i).unwrap_or(n);
        }
        // a.tar.gz / a.tar.zst ...
        if let Some(i) = n.rfind('.')
            && n.get(i + 1..).is_some_and(|e| e.eq_ignore_ascii_case("tar"))
        {
            n = n.get(..i).unwrap_or(n);
        }
    }
    n.to_string()
}

/// Name for "Add to <name>.vzip": folders keep their full name, files lose their last extension.
pub fn plain_stem(item: &Item) -> String {
    let name = file_name(&item.path);
    if item.is_dir {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name.get(..i).unwrap_or(name).to_string(),
        _ => name.to_string(),
    }
}

/// True when the verb should be shown for this selection.
pub fn verb_visible(verb: Verb, items: &[Item]) -> bool {
    if !verb.is_archive_verb() {
        return true;
    }
    if items.is_empty() || !items.iter().all(is_archive) {
        return false;
    }
    if verb == Verb::Inspect {
        return items.len() == 1;
    }
    true
}

fn shorten(name: &str) -> String {
    if name.chars().count() <= MAX_NAME_CHARS {
        return name.to_string();
    }
    let head: String = name.chars().take(MAX_NAME_CHARS - 3).collect();
    format!("{head}...")
}

/// Menu text treats `&` as a mnemonic marker; double it so names show literally.
fn menu_escape(s: &str) -> String {
    s.replace('&', "&&")
}

/// Menu title for a verb given the current selection (empty selection gives the generic title).
pub fn title(verb: Verb, items: &[Item]) -> String {
    match verb {
        Verb::ExtractHere => "Extract here".to_string(),
        Verb::ExtractToFolder => match items {
            [one] => {
                let stem = archive_stem(file_name(&one.path));
                format!("Extract to \"{}\\\"", menu_escape(&shorten(&stem)))
            }
            [] => "Extract to folder".to_string(),
            _ => "Extract each to its own folder".to_string(),
        },
        Verb::ExtractDialog => "Extract files...".to_string(),
        Verb::Inspect => "Inspect binary & telemetry".replace('&', "&&"),
        Verb::CompressVzip => {
            let name = match items {
                [] => String::new(),
                [one] => plain_stem(one),
                [first, ..] => parent_name(&first.path).to_string(),
            };
            if name.is_empty() {
                "Add to .vzip".to_string()
            } else {
                format!("Add to \"{}.vzip\"", menu_escape(&shorten(&name)))
            }
        }
        Verb::CompressDialog => "Add to archive...".to_string(),
    }
}

/// Quote one argument by the rules CommandLineToArgvW / the MSVCRT parser use.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // Double the run of backslashes, then escape the quote.
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(c);
            }
        }
    }
    // Backslashes before the closing quote must be doubled.
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// How to hand the selection to vaultzip.exe.
#[derive(Debug, PartialEq, Eq)]
pub enum Launch {
    /// Full command line (including the quoted exe path).
    Inline(String),
    /// Too long: the caller must write these paths to a list file and call `list_command_line`.
    NeedsList,
}

pub fn build_command_line(exe: &str, verb: Verb, paths: &[String]) -> Launch {
    let mut line = format!("{} context {}", quote_arg(exe), verb.id());
    for p in paths {
        line.push(' ');
        line.push_str(&quote_arg(p));
        if line.chars().count() > MAX_CMDLINE_CHARS {
            return Launch::NeedsList;
        }
    }
    Launch::Inline(line)
}

pub fn list_command_line(exe: &str, verb: Verb, list_file: &str) -> String {
    format!("{} context {} --list {}", quote_arg(exe), verb.id(), quote_arg(list_file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(p: &str) -> Item {
        Item { path: p.to_string(), is_dir: false }
    }
    fn dir(p: &str) -> Item {
        Item { path: p.to_string(), is_dir: true }
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_arg("abc"), "abc");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg(r"C:\My Dir\"), r#""C:\My Dir\\""#);
        assert_eq!(quote_arg(r"C:\dir\"), r"C:\dir\");
        assert_eq!(quote_arg(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_arg(r#"a\"b c"#), r#""a\\\"b c""#);
        assert_eq!(quote_arg(r"C:\a b\c.zip"), r#""C:\a b\c.zip""#);
    }

    #[test]
    fn names() {
        assert_eq!(file_name(r"C:\x\y\z.zip"), "z.zip");
        assert_eq!(file_name(r"C:\x\y\"), "y");
        assert_eq!(parent_name(r"C:\x\y\z.zip"), "y");
        assert_eq!(parent_name(r"C:\z"), "C:");
        assert_eq!(archive_stem("a.tar.gz"), "a");
        assert_eq!(archive_stem("a.b.zip"), "a.b");
        assert_eq!(archive_stem("a.vzip"), "a");
        assert_eq!(archive_stem("noext"), "noext");
    }

    #[test]
    fn visibility() {
        let z = vec![it(r"C:\a.ZIP")];
        let two = vec![it(r"C:\a.zip"), it(r"C:\b.7z")];
        let mixed = vec![it(r"C:\a.zip"), it(r"C:\b.txt")];
        let folder = vec![dir(r"C:\a.zip")];
        assert!(verb_visible(Verb::ExtractHere, &z));
        assert!(verb_visible(Verb::Inspect, &z));
        assert!(verb_visible(Verb::ExtractHere, &two));
        assert!(!verb_visible(Verb::Inspect, &two));
        assert!(!verb_visible(Verb::ExtractHere, &mixed));
        assert!(!verb_visible(Verb::ExtractHere, &folder));
        assert!(!verb_visible(Verb::ExtractHere, &[]));
        assert!(verb_visible(Verb::CompressVzip, &mixed));
        assert!(verb_visible(Verb::CompressDialog, &[]));
    }

    #[test]
    fn titles() {
        assert_eq!(title(Verb::ExtractHere, &[]), "Extract here");
        assert_eq!(title(Verb::ExtractToFolder, &[it(r"C:\p\Photos.tar.gz")]), "Extract to \"Photos\\\"");
        assert_eq!(title(Verb::ExtractToFolder, &[it(r"C:\a.zip"), it(r"C:\b.zip")]), "Extract each to its own folder");
        assert_eq!(title(Verb::CompressVzip, &[it(r"C:\p\notes.txt")]), "Add to \"notes.vzip\"");
        assert_eq!(title(Verb::CompressVzip, &[dir(r"C:\p\my.folder")]), "Add to \"my.folder.vzip\"");
        assert_eq!(title(Verb::CompressVzip, &[it(r"C:\p\a.txt"), it(r"C:\p\b.txt")]), "Add to \"p.vzip\"");
        assert_eq!(title(Verb::CompressVzip, &[it(r"C:\p\Tom & Jerry.txt")]), "Add to \"Tom && Jerry.vzip\"");
        assert_eq!(title(Verb::Inspect, &[]), "Inspect binary && telemetry");
        assert_eq!(title(Verb::CompressDialog, &[]), "Add to archive...");
        let long = format!(r"C:\{}.txt", "x".repeat(100));
        assert!(title(Verb::CompressVzip, &[it(&long)]).contains("..."));
    }

    #[test]
    fn command_lines() {
        let exe = r"C:\Program Files\VaultZip\vaultzip.exe";
        let paths = vec![r"C:\a b\x.zip".to_string(), r"C:\dir\".to_string()];
        assert_eq!(
            build_command_line(exe, Verb::ExtractHere, &paths),
            Launch::Inline(r#""C:\Program Files\VaultZip\vaultzip.exe" context extract-here "C:\a b\x.zip" C:\dir\"#.to_string())
        );
        let many: Vec<String> = (0..2000).map(|i| format!(r"C:\some\long\folder\name\file-{i:05}.zip")).collect();
        assert_eq!(build_command_line(exe, Verb::ExtractHere, &many), Launch::NeedsList);
        let few: Vec<String> = (0..10).map(|i| format!(r"C:\f{i}.zip")).collect();
        assert!(matches!(build_command_line(exe, Verb::Inspect, &few), Launch::Inline(_)));
        assert_eq!(
            list_command_line(exe, Verb::CompressVzip, r"C:\Temp\VaultZip\sel-1-2.txt"),
            r#""C:\Program Files\VaultZip\vaultzip.exe" context compress-vzip --list C:\Temp\VaultZip\sel-1-2.txt"#
        );
    }
}
