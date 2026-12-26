//! Markdown shown as it reads and edited in place (#42): the same thing the Mac app does with the system's text
//! engine, drawn here with the toolkit's own text layouts.
//!
//! The text is always the source, and nothing of it is rewritten by showing it. `styler` says how each source line
//! looks (which markers hide, what is bold, what is a picture); `layout` flows that into rows; `view` draws it and
//! takes the mouse and the keyboard; `editing` holds what Return, Tab and the like do to Markdown.

pub mod diagram;
pub mod editing;
pub mod figure;
pub mod export;
pub mod layout;
pub mod math;
pub mod model;
pub mod pictures;
pub mod styler;
pub mod view;

/// How a Markdown file is shown: as it is written, as it reads, or both side by side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkdownMode {
    Source,
    Split,
    Rendered,
}

impl MarkdownMode {
    /// As the settings file names it.
    pub fn name(self) -> &'static str {
        match self {
            MarkdownMode::Source => "source",
            MarkdownMode::Split => "split",
            MarkdownMode::Rendered => "rendered",
        }
    }

    pub fn named(name: &str) -> Option<MarkdownMode> {
        [MarkdownMode::Source, MarkdownMode::Split, MarkdownMode::Rendered].into_iter().find(|mode| mode.name() == name)
    }

    /// The one the switch goes to from this one: rendered, side by side, source, and round again.
    pub fn next(self) -> MarkdownMode {
        match self {
            MarkdownMode::Rendered => MarkdownMode::Split,
            MarkdownMode::Split => MarkdownMode::Source,
            MarkdownMode::Source => MarkdownMode::Rendered,
        }
    }
}

/// Whether a file is Markdown, by its name.
pub fn is_markdown(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => ["md", "markdown", "mdown", "mkd", "mkdn"].iter().any(|known| extension.eq_ignore_ascii_case(known)),
        _ => false,
    }
}

/// Where a link of a Markdown file leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// A web or mail address, for the system to open.
    Address(String),
    /// A file of the same repository, by its path from the root.
    File(String),
}

/// What `link` names, as it is written: an address, or the path of a file. None for what cannot be opened: a place in
/// the same page, another kind of address.
pub fn link_as_written(link: &str) -> Option<LinkTarget> {
    let link = link.trim();
    if link.is_empty() {
        return None;
    }
    let lower = link.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"].iter().any(|scheme| lower.starts_with(scheme)) {
        return Some(LinkTarget::Address(link.to_string()));
    }
    if link.starts_with('#') || link.contains("://") {
        return None;
    }
    let path = pictures::percent_decoded(link.split(['#', '?']).next().unwrap_or_default());
    (!path.is_empty()).then_some(LinkTarget::File(path))
}

/// Where `link`, as written in the Markdown file at `file` (its path from the repository's root), leads. None
/// for what cannot be opened, and for a path that leaves the repository.
pub fn link_target(file: &str, link: &str) -> Option<LinkTarget> {
    let path = match link_as_written(link)? {
        LinkTarget::File(path) => path,
        address => return Some(address),
    };
    let folder = file.rsplit_once('/').map_or("", |(folder, _)| folder);
    let joined = match path.strip_prefix('/') {
        Some(rooted) => rooted.to_string(),
        None if folder.is_empty() => path,
        None => format!("{folder}/{path}"),
    };
    // Each `..` steps out of a folder; one too many would leave the repository.
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| LinkTarget::File(parts.join("/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_lead_to_the_web_or_to_files_of_the_repository() {
        let file = |path: &str| Some(LinkTarget::File(path.to_string()));
        assert_eq!(link_target("README.md", " https://example.com/a?b#c "), Some(LinkTarget::Address("https://example.com/a?b#c".into())));
        assert_eq!(link_target("README.md", "MAILTO:someone@example.com"), Some(LinkTarget::Address("MAILTO:someone@example.com".into())));
        assert_eq!(link_target("README.md", "docs/guide.md#install"), file("docs/guide.md"));
        assert_eq!(link_target("docs/guide.md", "../README.md"), file("README.md"));
        assert_eq!(link_target("docs/guide.md", "./images/a%20b.png?raw=1"), file("docs/images/a b.png"));
        assert_eq!(link_target("docs/zh/guide.md", "/LICENSE"), file("LICENSE"));
        assert_eq!(link_target("docs/guide.md", "..\\README.md"), file("README.md"));
        // A place in the same page, another kind of address, a path out of the repository, nothing.
        assert_eq!(link_target("README.md", "#features"), None);
        assert_eq!(link_target("README.md", "ftp://example.com/file"), None);
        assert_eq!(link_target("docs/guide.md", "../../outside.md"), None);
        assert_eq!(link_target("README.md", "   "), None);
        assert_eq!(link_target("README.md", "./"), None);
    }

    #[test]
    fn markdown_files_are_known_by_their_names() {
        assert!(is_markdown("README.md") && is_markdown("docs/GUIDE.zh-CN.MD") && is_markdown("a\\b.markdown") && is_markdown("x.mkd"));
        assert!(!is_markdown("md") && !is_markdown(".md") && !is_markdown("notes.txt") && !is_markdown("folder.md/file"));
        for mode in [MarkdownMode::Source, MarkdownMode::Split, MarkdownMode::Rendered] {
            assert_eq!(MarkdownMode::named(mode.name()), Some(mode));
            assert_eq!(mode.next().next().next(), mode);
        }
        assert_eq!(MarkdownMode::named("preview"), None);
    }
}
