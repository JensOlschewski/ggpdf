#[derive(Default)]
pub struct Cli {
    /// Print effective config as TOML and exit.
    /// Runs before PDFium loads, so it works without the library.
    pub print_config: bool,
    /// Headless: render the `assets/test-pdfs/` fixtures with red char boxes to
    /// `debug_out/*_{fixed,naive}.png`, for eyes-on check of box alignment
    /// (`naive` ignores page rotation, as a counter-example). Run from repo root.
    /// Needs PDFium, opens no window.
    pub dump: bool,
    /// Headless: time each load and render step on one real PDF, for "this file
    /// is slow" reports. Prints startup (config, PDFium), then document-level
    /// costs (open, page count, `Viewer::load` on the UI thread,
    /// `measure_page_sizes` on a background thread). Then, for sampled pages:
    /// render, text extraction, `position_chars`, `group_into_lines`, and a
    /// sharp-tile profile.
    ///
    /// ```sh
    /// cargo run --release -- --profile big.pdf > profile.txt
    /// ```
    pub profile: Option<String>,
    /// Opened as tabs, in order. Empty means the app falls back to a sample tab.
    pub files: Vec<String>,
}

impl Cli {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut cli = Cli::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--print-config" => cli.print_config = true,
                "--dump" => cli.dump = true,
                "--profile" => cli.profile = args.next(),
                _ => cli.files.push(arg),
            }
        }
        cli
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn empty() {
        let c = parse(&[]);
        assert!(!c.dump && !c.print_config && c.profile.is_none() && c.files.is_empty());
    }

    #[test]
    fn profile_value_is_not_a_file() {
        let c = parse(&["--profile", "x.pdf", "a.pdf"]);
        assert_eq!(c.profile.as_deref(), Some("x.pdf"));
        assert_eq!(c.files, ["a.pdf"]);
    }

    #[test]
    fn trailing_profile_is_none() {
        assert!(parse(&["--profile"]).profile.is_none());
    }

    #[test]
    fn flags_mixed_with_files() {
        let c = parse(&["a.pdf", "--dump", "b.pdf"]);
        assert!(c.dump);
        assert_eq!(c.files, ["a.pdf", "b.pdf"]);
    }
}
