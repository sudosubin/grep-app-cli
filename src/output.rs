use std::io::Cursor;
use std::path::Path;

use crossterm::style::{
    Attribute, Color, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor,
};
use syntect::{
    easy::HighlightLines,
    highlighting::{Style, Theme, ThemeSet},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};

use crate::parser::SearchResult;

const THEME_DARK: &[u8] = include_bytes!("../assets/github-dark.tmTheme");
const THEME_LIGHT: &[u8] = include_bytes!("../assets/github-light.tmTheme");

// ── Color palette ───────────────────────────────────────────────────

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

struct Palette {
    heading: Color,
    repo: Color,
    match_bg: Color,
    info: Color,
    separator: Color,
}

impl Palette {
    fn dark() -> Self {
        Self {
            heading: rgb(63, 185, 80),
            repo: rgb(88, 166, 255),
            match_bg: rgb(120, 70, 10),
            info: rgb(139, 148, 158),
            separator: rgb(110, 118, 129),
        }
    }

    fn light() -> Self {
        Self {
            heading: rgb(26, 127, 55),
            repo: rgb(9, 105, 218),
            match_bg: rgb(255, 220, 160),
            info: rgb(101, 109, 118),
            separator: rgb(208, 215, 222),
        }
    }
}

// ── Printer ─────────────────────────────────────────────────────────

pub struct Printer {
    syntax_set: SyntaxSet,
    theme: Theme,
    palette: Palette,
}

impl Printer {
    pub fn new() -> Self {
        let is_light = matches!(terminal_light::luma(), Ok(l) if l > 0.6);
        let theme_data = if is_light { THEME_LIGHT } else { THEME_DARK };
        let theme = ThemeSet::load_from_reader(&mut Cursor::new(theme_data))
            .expect("bundled theme must be valid");

        Self {
            syntax_set: SyntaxSet::load_defaults_newlines(),
            theme,
            palette: if is_light {
                Palette::light()
            } else {
                Palette::dark()
            },
        }
    }

    pub fn print_results(&self, results: &[SearchResult], query: &str, case_sensitive: bool) {
        let p = &self.palette;

        if results.is_empty() {
            println!("{}No results found.{RST}", fg(p.info));
            return;
        }

        println!(
            "{}{}Found {} result(s):{RST}",
            fg(p.heading),
            BOLD,
            results.len()
        );
        println!();

        for (i, result) in results.iter().enumerate() {
            self.print_result(result, query, case_sensitive);
            if i < results.len() - 1 {
                println!("{}{}{RST}", fg(p.separator), "─".repeat(60));
                println!();
            }
        }
    }

    fn print_result(&self, result: &SearchResult, query: &str, case_sensitive: bool) {
        let p = &self.palette;

        // Header: repo + license
        if result.license != "Unknown" {
            println!(
                "{}{BOLD}● {}{RST} {}{}{RST}",
                fg(p.repo),
                result.repository,
                fg(p.info),
                result.license
            );
        } else {
            println!("{}{BOLD}● {}{RST}", fg(p.repo), result.repository);
        }

        // URL
        println!("  {}{UL}{}{RST}", fg(p.info), result.url);
        println!();

        // File path (aligned with source: 2 + 5 + 1 = 8 chars indent)
        println!("        File: {BOLD}{}{RST}", result.path);

        // Snippets
        let syntax = self.syntax_for_path(&result.path);
        let mut prev_end: Option<u64> = None;
        let last_idx = result.snippets.len().saturating_sub(1);

        for (idx, snippet) in result.snippets.iter().enumerate() {
            if let Some(end) = prev_end
                && snippet.start_line > end + 1
            {
                println!("  {DIM}{:>5}{RST}", "⋮");
            }

            let mut hl = HighlightLines::new(syntax, &self.theme);
            let code = snippet.lines.join("\n") + "\n";

            for (offset, line_text) in LinesWithEndings::from(&code).enumerate() {
                let line_num = snippet.start_line + offset as u64;
                let ranges = hl
                    .highlight_line(line_text, &self.syntax_set)
                    .unwrap_or_default();
                let colored = self.highlight_matches(&ranges, line_text, query, case_sensitive);
                print!("  {DIM}{line_num:>5}{RST} {colored}");
            }

            prev_end = Some(snippet.start_line + snippet.lines.len().saturating_sub(1) as u64);
            if idx == last_idx {
                println!();
            }
        }
    }

    fn syntax_for_path<'a>(&'a self, path: &str) -> &'a syntect::parsing::SyntaxReference {
        let ext = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");

        let mapped = match ext {
            "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => "js",
            "kt" | "kts" => "java",
            "swift" => "c",
            "dart" => "java",
            "toml" => "yaml",
            "dockerfile" | "Dockerfile" => "sh",
            "vue" | "svelte" => "html",
            other => other,
        };

        self.syntax_set
            .find_syntax_by_extension(mapped)
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text())
    }

    fn highlight_matches(
        &self,
        ranges: &[(Style, &str)],
        line: &str,
        query: &str,
        case_sensitive: bool,
    ) -> String {
        let matches = match_byte_ranges(line, query, case_sensitive);
        if matches.is_empty() {
            return styled_line(ranges);
        }

        let bg = SetBackgroundColor(self.palette.match_bg).to_string();
        let mut out = String::new();
        let mut pos: usize = 0;

        for &(style, text) in ranges {
            let span = pos..pos + text.len();
            let sfg = style_fg(style);

            if !matches
                .iter()
                .any(|(ms, me)| *ms < span.end && *me > span.start)
            {
                out.push_str(&sfg);
                out.push_str(text);
            } else {
                let mut i = 0;
                while i < text.len() {
                    let abs = pos + i;
                    let in_match = matches.iter().any(|(ms, me)| abs >= *ms && abs < *me);
                    let run_end = next_boundary(&matches, abs, in_match, pos, text.len());
                    let chunk = &text[i..run_end];

                    if in_match {
                        out.push_str(&bg);
                        out.push_str(&BOLD.to_string());
                        out.push_str(&sfg);
                        out.push_str(chunk);
                        out.push_str(&RST.to_string());
                    } else {
                        out.push_str(&sfg);
                        out.push_str(chunk);
                    }
                    i = run_end;
                }
            }
            pos += text.len();
        }
        out.push_str(&RST.to_string());
        out
    }
}

// ── Rendering helpers ───────────────────────────────────────────────

const BOLD: SetAttribute = SetAttribute(Attribute::Bold);
const DIM: SetAttribute = SetAttribute(Attribute::Dim);
const UL: SetAttribute = SetAttribute(Attribute::Underlined);
const RST: ResetColor = ResetColor;

fn fg(color: Color) -> SetForegroundColor {
    SetForegroundColor(color)
}

fn style_fg(style: Style) -> String {
    let c = style.foreground;
    SetForegroundColor(Color::Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    })
    .to_string()
}

fn styled_line(ranges: &[(Style, &str)]) -> String {
    let mut out = String::new();
    for &(style, text) in ranges {
        out.push_str(&style_fg(style));
        out.push_str(text);
    }
    out.push_str(&RST.to_string());
    out
}

/// Find the next transition point between match/non-match regions.
fn next_boundary(
    matches: &[(usize, usize)],
    abs: usize,
    in_match: bool,
    span_start: usize,
    text_len: usize,
) -> usize {
    let limit = text_len;
    if in_match {
        matches
            .iter()
            .filter(|(ms, me)| abs >= *ms && abs < *me)
            .map(|(_, me)| me.saturating_sub(span_start).min(limit))
            .min()
    } else {
        matches
            .iter()
            .filter(|(ms, _)| *ms > abs)
            .map(|(ms, _)| ms.saturating_sub(span_start).min(limit))
            .min()
    }
    .unwrap_or(limit)
}

/// Return non-overlapping match ranges in the original line's UTF-8 bytes.
fn match_byte_ranges(line: &str, query: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }

    let find = |text: &str, needle: &str| {
        text.match_indices(needle)
            .map(|(start, matched)| (start, start + matched.len()))
            .collect::<Vec<_>>()
    };
    if case_sensitive {
        return find(line, query);
    }

    // Lowercase the whole string to preserve context-sensitive casing such as Greek final sigma.
    let lower = line.to_lowercase();
    let mut matches = find(&lower, &query.to_lowercase());
    if matches.is_empty() || line.is_ascii() {
        return matches;
    }

    let mut origins = Vec::with_capacity(lower.len());
    for (offset, ch) in line.char_indices() {
        let len: usize = ch.to_lowercase().map(char::len_utf8).sum();
        origins.resize(origins.len() + len, offset);
    }
    if origins.len() != lower.len() {
        return Vec::new();
    }

    // Map the last matched byte to the full original character, even for `i` in `İ`.
    for (start, end) in &mut matches {
        *start = origins[*start];
        *end = line.ceil_char_boundary(origins[*end - 1] + 1);
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::match_byte_ranges;

    #[test]
    fn match_ranges_use_original_bytes() {
        assert_eq!(match_byte_ranges("İi", "i", true), vec![(2, 3)]);

        for (line, query, expected) in [
            ("Hello HELLO", "hello", vec![(0, 5), (6, 11)]),
            ("İşlem", "şlem", vec![(2, 7)]),
            ("\u{212A}elvin", "kelvin", vec![(0, 8)]),
            ("İ", "i", vec![(0, 2)]),
            ("xİy", "i", vec![(1, 3)]),
            ("İaİa", "a", vec![(2, 3), (5, 6)]),
            ("ΟΣ", "ος", vec![(0, 4)]),
            ("İ", "", vec![]),
        ] {
            assert_eq!(
                match_byte_ranges(line, query, false),
                expected,
                "{line:?} / {query:?}"
            );
        }
    }
}
