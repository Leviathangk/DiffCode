//! A list of folders, one to a line, as another program keeps it or a file manager copies it (#227).

use std::path::PathBuf;

use crate::{compared_files, ssh};

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// As it was written, without the spaces around it.
    pub text: String,
    /// What it names; none when that is no whole path of this computer.
    pub path: Option<PathBuf>,
}

/// The lines of `text` that hold something, each place once.
pub fn parse(text: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for text in text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|t| !t.is_empty()) {
        let path = compared_files::parse(text).filter(|p| !ssh::is_remote(p));
        if !lines.iter().any(|l| if path.is_some() { l.path == path } else { l.text == text }) {
            lines.push(Line { text: text.to_string(), path });
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::home_dir;

    #[test]
    fn a_line_is_a_folder() {
        let (shop, tools) = if cfg!(windows) { ("D:\\code\\shop app", "D:/code/tools") } else { ("/code/shop app", "/code/tools") };
        let text = format!("\u{feff}  {shop} \r\n\r\n\"{shop}\"\n{tools}\n{tools}/\n~/work\nshop\nme@server:/srv/app\nshop\n\t\n");
        let lines = parse(&text);
        let paths: Vec<_> = lines.iter().map(|l| l.path.clone()).collect();
        assert_eq!(paths, [Some(shop.into()), Some(tools.into()), Some(home_dir().join("work")), None, None]);
        let texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, [shop, tools, "~/work", "shop", "me@server:/srv/app"]);
        assert!(parse(" \r\n\n").is_empty());
    }
}
