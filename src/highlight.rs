//! Colouring code in the preview: a few colours only, as in the editor.
//! Keywords, functions, strings, types, literals and comments stand out;
//! everything else is plain text.

use std::path::Path;
use std::sync::OnceLock;

use iced::Color;
use serde::Deserialize;
use syntect::highlighting::{
    Color as Ink, HighlightIterator, HighlightState, Highlighter, ScopeSelectors, StyleModifier,
    Theme, ThemeItem, ThemeSettings,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// What a piece of code is, as far as its colour goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hue {
    Plain,
    Keyword,
    Function,
    String,
    Type,
    Constant,
    Comment,
}

const HUES: [Hue; 7] = [
    Hue::Plain,
    Hue::Keyword,
    Hue::Function,
    Hue::String,
    Hue::Type,
    Hue::Constant,
    Hue::Comment,
];

/// Code, cut into runs of one hue.
pub type Spans = Vec<(Hue, String)>;

/// The `[syntax]` table of the config: a colour for each hue, `#rrggbb`.
/// Plain text and comments follow the theme unless set.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Colours {
    pub keyword: Option<String>,
    pub function: Option<String>,
    pub string: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub constant: Option<String>,
    pub comment: Option<String>,
}

impl Colours {
    pub fn check(&self) -> Result<(), String> {
        for (field, value) in self.fields() {
            if let Some(value) = value
                && moth_ui::theme::parse_colour(value).is_none()
            {
                return Err(format!(
                    "syntax.{field}: \"{value}\" is not a colour like \"#c678dd\""
                ));
            }
        }
        Ok(())
    }

    fn fields(&self) -> [(&'static str, &Option<String>); 6] {
        [
            ("keyword", &self.keyword),
            ("function", &self.function),
            ("string", &self.string),
            ("type", &self.kind),
            ("constant", &self.constant),
            ("comment", &self.comment),
        ]
    }
}

static COLOURS: OnceLock<[Color; 7]> = OnceLock::new();

/// Sets the colours, once, after the style is set.
pub fn init(colours: &Colours) {
    let pick = |value: &Option<String>, default: Color| {
        value
            .as_deref()
            .and_then(moth_ui::theme::parse_colour)
            .map(|[r, g, b]| Color::from_rgb8(r, g, b))
            .unwrap_or(default)
    };
    let _ = COLOURS.set([
        moth_ui::style::text_color(),
        pick(&colours.keyword, Color::from_rgb8(0xc6, 0x78, 0xdd)),
        pick(&colours.function, Color::from_rgb8(0x61, 0xaf, 0xef)),
        pick(&colours.string, Color::from_rgb8(0x98, 0xc3, 0x79)),
        pick(&colours.kind, Color::from_rgb8(0xe5, 0xc0, 0x7b)),
        pick(&colours.constant, Color::from_rgb8(0xd1, 0x9a, 0x66)),
        pick(&colours.comment, moth_ui::style::faint()),
    ]);
}

pub fn colour(hue: Hue) -> Color {
    COLOURS
        .get()
        .map_or(moth_ui::style::text_color(), |c| c[hue as usize])
}

/// Loads the languages ahead of the first preview of code, which would
/// otherwise wait for them.
pub fn warm() {
    std::thread::spawn(|| {
        syntaxes();
        theme();
    });
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// A theme whose "colours" are hues: the red channel says which.
fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let rule = |scopes: &str, hue: Hue| ThemeItem {
            scope: scopes.parse::<ScopeSelectors>().expect("scope selectors"),
            style: StyleModifier {
                foreground: Some(ink(hue)),
                background: None,
                font_style: None,
            },
        };
        Theme {
            settings: ThemeSettings {
                foreground: Some(ink(Hue::Plain)),
                ..ThemeSettings::default()
            },
            scopes: vec![
                rule("comment, punctuation.definition.comment", Hue::Comment),
                rule(
                    "string, punctuation.definition.string, markup.raw",
                    Hue::String,
                ),
                rule(
                    "constant.numeric, constant.language, constant.character, \
                     constant.other, support.constant",
                    Hue::Constant,
                ),
                rule("keyword, storage, markup.heading", Hue::Keyword),
                // Operators are punctuation, not words.
                rule("keyword.operator, punctuation", Hue::Plain),
                rule("keyword.operator.word", Hue::Keyword),
                rule(
                    "entity.name.function, support.function, variable.function, \
                     markup.underline.link",
                    Hue::Function,
                ),
                rule(
                    "entity.name.type, entity.name.class, entity.name.struct, \
                     entity.name.enum, entity.name.trait, support.type, support.class, \
                     storage.type.primitive",
                    Hue::Type,
                ),
            ],
            ..Theme::default()
        }
    })
}

fn ink(hue: Hue) -> Ink {
    Ink {
        r: hue as u8,
        g: 0,
        b: 0,
        a: 255,
    }
}

/// The language of the file at `path` holding `text`: by its name, else
/// by its first line (`#!/bin/sh`). Plain text has none.
fn language(path: &Path, text: &str) -> Option<&'static SyntaxReference> {
    let set = syntaxes();
    let name = path.file_name()?.to_string_lossy();
    let ext = path.extension().map(|e| e.to_string_lossy());
    let found = ext
        .as_deref()
        .and_then(|ext| set.find_syntax_by_extension(ext))
        // Names that are their own kind: Makefile, Dockerfile, .bashrc.
        .or_else(|| set.find_syntax_by_extension(&name))
        .or_else(|| set.find_syntax_by_first_line(text.lines().next()?))?;
    (found.name != "Plain Text").then_some(found)
}

/// `text` (from the file at `path`) cut into coloured runs, or nothing if
/// it is not in a language Silverfish knows.
pub fn highlight(path: &Path, text: &str) -> Option<Spans> {
    let syntax = language(path, text)?;
    let set = syntaxes();
    let highlighter = Highlighter::new(theme());
    let mut parse = ParseState::new(syntax);
    let mut state = HighlightState::new(&highlighter, ScopeStack::new());
    let mut spans: Spans = Vec::new();
    for line in syntect::util::LinesWithEndings::from(text) {
        // A line the grammar cannot take ends the colouring; the rest is
        // plain.
        let Ok(ops) = parse.parse_line(line, set) else {
            spans.push((Hue::Plain, line.to_owned()));
            continue;
        };
        for (style, piece) in HighlightIterator::new(&mut state, &ops, line, &highlighter) {
            let hue = HUES
                .get(style.foreground.r as usize)
                .copied()
                .unwrap_or(Hue::Plain);
            match spans.last_mut() {
                Some((last, run)) if *last == hue || piece.trim().is_empty() => run.push_str(piece),
                _ => spans.push((hue, piece.to_owned())),
            }
        }
    }
    Some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hue_of(spans: &Spans, word: &str) -> Option<Hue> {
        spans
            .iter()
            .find(|(_, run)| run.contains(word))
            .map(|(hue, _)| *hue)
    }

    #[test]
    fn code_gets_its_hues() {
        let spans = highlight(
            Path::new("main.rs"),
            "// note\nfn main() {\n    let x = \"hi\";\n}\n",
        )
        .unwrap();
        assert_eq!(hue_of(&spans, "note"), Some(Hue::Comment));
        assert_eq!(hue_of(&spans, "fn"), Some(Hue::Keyword));
        assert_eq!(hue_of(&spans, "main"), Some(Hue::Function));
        assert_eq!(hue_of(&spans, "hi"), Some(Hue::String));
        // Nothing is lost.
        let joined: String = spans.iter().map(|(_, run)| run.as_str()).collect();
        assert!(joined.ends_with("}\n"));
    }

    #[test]
    fn nix_shell_scripts_and_plain_text() {
        assert!(highlight(Path::new("flake.nix"), "{ a = 1; }\n").is_some());
        assert!(highlight(Path::new("run"), "#!/bin/sh\necho hi\n").is_some());
        assert!(highlight(Path::new("notes.txt"), "just words\n").is_none());
    }
}
