use std::borrow::Cow;

use winnow::{
    ascii::{alpha1, alphanumeric1, dec_uint, digit1, space0},
    combinator::{alt, delimited, preceded, separated, terminated},
    error::ErrMode,
    error::ErrorKind,
    stream::Stream as _,
    token::{literal, take_while},
    Parser,
};

use super::util::*;
use super::{Error, ErrorDetail, Input, Result};
use crate::color_context::{
    BaseColor, Change, ChangeSet, Color, Color16, Color256, ColorKind, ColorRgb, ColorTag,
    Intensity,
};

/// Indicates wether a colored is specified by the prefix "fg:" or "bg:".
#[derive(Debug, Clone, Copy)]
enum Specified {
    True,
    False,
}

impl Specified {
    #[inline]
    fn is_true(&self) -> bool {
        matches!(self, Specified::True)
    }
}

/// Indicates a color has to be searched in its lowercase or uppercase version.
#[derive(Debug, Clone, Copy)]
enum Case {
    Uppercase,
    Lowercase,
}

/// Parses a color tag.
pub fn color_tag<'a>(input: &mut Input<'a>) -> Result<'a, ColorTag<'a>> {
    let tag = alt((
        ("</", space0, ">").map(|_| (true, vec![])),
        delimited(
            "<",
            alt((
                preceded("/", spaced(separated(1.., spaced(attr), spaced(","))))
                    .map(|attrs| (true, attrs)),
                separated(1.., spaced(attr), spaced(",")).map(|attrs| (false, attrs)),
            )),
            ">",
        ),
    ));

    with_failure_message(
        tag.with_taken()
            .map(|((is_close, changes), source)| ColorTag {
                source: Some(source),
                span: None,
                is_close,
                change_set: ChangeSet::from(changes.as_ref()),
            }),
        "Unable to parse this tag",
    )
    .parse_next(input)
}

/// Parses any attributes inside a color tag.
fn attr<'a>(input: &mut Input<'a>) -> Result<'a, Change> {
    let mut parser = alt((
        style_attr,
        (color_kind_specifier, specified_color).map(|(kind, color)| kind.to_change(color)),
        color_16(Case::Lowercase).map(|color_16| Change::Foreground(Color::Color16(color_16))),
        color_256(Specified::False).map(|(color_256, color_kind)| {
            color_kind.unwrap().to_change(Color::Color256(color_256))
        }),
        color_rgb(Specified::False).map(|(color_rgb, color_kind)| {
            color_kind.unwrap().to_change(Color::ColorRgb(color_rgb))
        }),
        color_16(Case::Uppercase).map(|color_16| Change::Background(Color::Color16(color_16))),
    ));

    let start = input.checkpoint();
    parser.parse_next(input).map_err(|e| match e {
        ErrMode::Backtrack(_) => {
            input.reset(&start);
            let msg = match alphanumeric1::<&str, Error>(input) {
                Ok(attr) => format!("Unknown color attribute: <{attr}>"),
                Err(_) => "Unable to parse this attribute".to_string(),
            };
            input.reset(&start);
            ErrMode::Cut(Error::new(
                input,
                ErrorKind::Token,
                Some(ErrorDetail::new(input, msg)),
            ))
        }
        e => e,
    })
}

/// Parses a style attribute.
fn style_attr<'a>(input: &mut Input<'a>) -> Result<'a, Change> {
    let start = input.checkpoint();
    let word = alpha1.parse_next(input)?;
    let change = match word {
        "s" | "strong" | "bold" | "em" => Change::Bold,
        "dim" => Change::Dim,
        "u" | "underline" => Change::Underline,
        "i" | "italic" | "italics" => Change::Italics,
        "blink" => Change::Blink,
        "strike" => Change::Strike,
        "reverse" | "rev" => Change::Reverse,
        "conceal" | "hide" => Change::Conceal,
        _ => {
            input.reset(&start);
            return Err(ErrMode::Backtrack(Error::new(input, ErrorKind::Tag, None)));
        }
    };
    Ok(change)
}

/// Parses specifiers like `"bg:"`.
fn color_kind_specifier<'a>(input: &mut Input<'a>) -> Result<'a, ColorKind> {
    check_parser_before_failure(
        (spaced(alpha1), spaced(":")),
        terminated(
            alt((
                alt(("fg", "f")).map(|_| ColorKind::Foreground),
                alt(("bg", "b")).map(|_| ColorKind::Background),
            )),
            spaced(":"),
        ),
        "Unknown specifier, allowed specifiers are \"bg\" or \"fg\" (shortcuts: \"b\" or \"f\")",
    )
    .parse_next(input)
}

/// Parses a color which has been prefixed by a specifier like `"bg:"` or `"fg:"`.
fn specified_color<'a>(input: &mut Input<'a>) -> Result<'a, Color> {
    with_failure_message(
        alt((
            color_16(Case::Lowercase).map(Color::Color16),
            color_256(Specified::True).map(|(color, _)| Color::Color256(color)),
            color_rgb(Specified::True).map(|(color, _)| Color::ColorRgb(color)),
        )),
        "Unknown color",
    )
    .parse_next(input)
}

/// Parses a basic color like `"blue"`, `"b"`, `"blue!"`, `"bright-blue"`, with the given letter
/// case.
fn color_16<'a>(letter_case: Case) -> impl Parser<Input<'a>, Color16, Error<'a>> {
    move |input: &mut _| {
        let bright_prefix = match letter_case {
            Case::Uppercase => "BRIGHT-",
            Case::Lowercase => "bright-",
        };
        alt((
            preceded(literal(bright_prefix), base_color(letter_case))
                .map(|base_color| Color16::new(base_color, Intensity::Bright)),
            (spaced(base_color(letter_case)), is_present(spaced("!")))
                .map(|(base_color, is_bright)| Color16::new(base_color, Intensity::new(is_bright))),
        ))
        .parse_next(input)
    }
}

/// Parses a 256-color color, like `"pal(42)"`. If the color to parse is declared as "specified",
/// the only the lowercase functions will be available.
fn color_256<'a>(
    specified: Specified,
) -> impl Parser<Input<'a>, (Color256, Option<ColorKind>), Error<'a>> {
    const PALETTE_FAILURE_MESSAGE: &str = "Palette color must a number between 0 and 255";

    fn pal_color<'a>(input: &mut Input<'a>) -> Result<'a, u8> {
        with_failure_message(dec_uint, PALETTE_FAILURE_MESSAGE).parse_next(input)
    }

    fn pal_fn<'a>(
        name1: &'a str,
        name2: &'a str,
        name3: &'a str,
    ) -> impl Parser<Input<'a>, u8, Error<'a>> {
        let function_names = alt((literal(name1), literal(name2), literal(name3)));
        function(
            function_names,
            with_failure_message(pal_color, PALETTE_FAILURE_MESSAGE),
        )
    }

    fn pal_lower<'a>(input: &mut Input<'a>) -> Result<'a, Color256> {
        alt((
            pal_fn("palette", "pal", "p"),
            check_parser_before_failure(digit1, dec_uint, PALETTE_FAILURE_MESSAGE),
        ))
        .map(Color256)
        .parse_next(input)
    }

    fn pal_upper<'a>(input: &mut Input<'a>) -> Result<'a, Color256> {
        pal_fn("PALETTE", "PAL", "P")
            .map(Color256)
            .parse_next(input)
    }

    if specified.is_true() {
        |input: &mut _| pal_lower.map(|color| (color, None)).parse_next(input)
    } else {
        |input: &mut _| {
            alt((
                pal_lower.map(|color| (color, Some(ColorKind::Foreground))),
                pal_upper.map(|color| (color, Some(ColorKind::Background))),
            ))
            .parse_next(input)
        }
    }
}

/// Parses a true-color color, like `"rgb(10,20,30)"`. If the color to parse is declared as
/// "specified", the only the lowercase functions will be available.
fn color_rgb<'a>(
    specified: Specified,
) -> impl Parser<Input<'a>, (ColorRgb, Option<ColorKind>), Error<'a>> {
    fn component<'a>(input: &mut Input<'a>) -> Result<'a, u8> {
        with_failure_message(
            dec_uint,
            "Bad RGB color component: must be a number between 0 and 255",
        )
        .parse_next(input)
    }

    fn rgb_fn(name: &str) -> impl Parser<Input<'_>, ColorRgb, Error<'_>> {
        function(
            literal(name),
            with_failure_message(
                (component, spaced(","), component, spaced(","), component),
                "Wrong arguments: expects 3 numbers between 0 and 255, separated by commas",
            ),
        )
        .map(|(r, _, g, _, b)| ColorRgb { r, g, b })
    }

    fn rgb_lower<'a>(input: &mut Input<'a>) -> Result<'a, ColorRgb> {
        rgb_fn("rgb").parse_next(input)
    }

    fn rgb_upper<'a>(input: &mut Input<'a>) -> Result<'a, ColorRgb> {
        rgb_fn("RGB").parse_next(input)
    }

    if specified.is_true() {
        |input: &mut _| {
            alt((rgb_lower, hex_rgb_color))
                .map(|color| (color, None))
                .parse_next(input)
        }
    } else {
        |input: &mut _| {
            alt((
                rgb_lower.map(|color| (color, Some(ColorKind::Foreground))),
                rgb_upper.map(|color| (color, Some(ColorKind::Background))),
                hex_rgb_color.map(|color| (color, Some(ColorKind::Foreground))),
            ))
            .parse_next(input)
        }
    }
}

/// Parses an HTML-like color like `"#aabbcc"`.
fn hex_rgb_color<'a>(input: &mut Input<'a>) -> Result<'a, ColorRgb> {
    fn component<'a>(input: &mut Input<'a>) -> Result<'a, u8> {
        take_while(2, |c: char| c.is_ascii_hexdigit())
            .try_map(|input| u8::from_str_radix(input, 16))
            .parse_next(input)
    }

    preceded(
        "#",
        with_failure_message(
            (component.by_ref(), component.by_ref(), component.by_ref()),
            "Bad hexadecimal color code",
        ),
    )
    .map(|(r, g, b)| ColorRgb { r, g, b })
    .parse_next(input)
}

/// Parses a base color name, like "blue", "red", in the given letter case.
fn base_color<'a>(letter_case: Case) -> impl Parser<Input<'a>, BaseColor, Error<'a>> {
    move |input: &mut Input<'a>| {
        let start = input.checkpoint();

        let word = match letter_case {
            Case::Uppercase => {
                let word = uppercase_word.parse_next(input)?;
                Cow::Owned(word.to_ascii_lowercase())
            }
            Case::Lowercase => {
                let word = lowercase_word.parse_next(input)?;
                Cow::Borrowed(word)
            }
        };
        let base_color = match word.as_ref() {
            "k" | "black" => BaseColor::Black,
            "r" | "red" => BaseColor::Red,
            "g" | "green" => BaseColor::Green,
            "y" | "yellow" => BaseColor::Yellow,
            "b" | "blue" => BaseColor::Blue,
            "m" | "magenta" => BaseColor::Magenta,
            "c" | "cyan" => BaseColor::Cyan,
            "w" | "white" => BaseColor::White,
            _ => {
                input.reset(&start);
                return Err(ErrMode::Backtrack(Error::new(input, ErrorKind::Tag, None)));
            }
        };
        Ok(base_color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color_context::{BaseColor, Color, Color16, Intensity};

    macro_rules! tag {
        ($source:expr, $is_close:expr, $($changes:expr),*) => {
            ColorTag {
                source: Some($source),
                span: None,
                is_close: $is_close,
                change_set: ChangeSet::from(&[$($changes),*][..]),
            }
        };
    }
    macro_rules! open_tag {
        ($source:expr, [ $($changes:expr),* $(,)? ]) => { tag!($source, false, $($changes),*) };
    }
    macro_rules! close_tag {
        ($source:expr, [ $($changes:expr),* $(,)? ]) => { tag!($source, true, $($changes),*) };
    }
    macro_rules! color16 {
        ($base_color:ident, $intensity:ident) => {
            Color::Color16(Color16::new(BaseColor::$base_color, Intensity::$intensity))
        };
    }

    #[test]
    fn parse_change() {
        let change = attr.parse_peek("b").unwrap().1;
        assert_eq!(change, Change::Foreground(color16!(Blue, Normal)));
        let change = attr.parse_peek("s").unwrap().1;
        assert_eq!(change, Change::Bold);
    }

    #[test]
    fn parse_tag() {
        let tag = color_tag.parse_peek("<s>").unwrap().1;
        assert_eq!(tag, open_tag!("<s>", [Change::Bold]));

        let tag = color_tag.parse_peek("<s,y!>...").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<s,y!>",
                [Change::Bold, Change::Foreground(color16!(Yellow, Bright)),]
            )
        );

        let tag = color_tag.parse_peek("</u,y,k,B>...").unwrap().1;
        assert_eq!(
            tag,
            close_tag!(
                "</u,y,k,B>",
                [
                    Change::Underline,
                    Change::Foreground(color16!(Black, Normal)),
                    Change::Background(color16!(Blue, Normal)),
                ]
            )
        );
    }

    #[test]
    fn parse_color256() {
        let tag = color_tag.parse_peek("<48>").unwrap().1;
        assert_eq!(
            tag,
            open_tag!("<48>", [Change::Foreground(Color::Color256(Color256(48)))])
        );
        let tag = color_tag.parse_peek("<fg:48>").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<fg:48>",
                [Change::Foreground(Color::Color256(Color256(48)))]
            )
        );
        let tag = color_tag.parse_peek("<bg:48>").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<bg:48>",
                [Change::Background(Color::Color256(Color256(48)))]
            )
        );
        let tag = color_tag.parse_peek("<PAL(48)>").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<PAL(48)>",
                [Change::Background(Color::Color256(Color256(48)))]
            )
        );
    }

    #[test]
    fn parse_color_rgb() {
        let tag = color_tag.parse_peek("<rgb(1,2,3)>").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<rgb(1,2,3)>",
                [Change::Foreground(Color::ColorRgb(ColorRgb {
                    r: 1,
                    g: 2,
                    b: 3
                }))]
            )
        );

        let tag = color_tag.parse_peek("<RGB(1,2,3)>").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<RGB(1,2,3)>",
                [Change::Background(Color::ColorRgb(ColorRgb {
                    r: 1,
                    g: 2,
                    b: 3
                }))]
            )
        );

        let tag = color_tag.parse_peek("<rgb( 1 , 2 , 3  )>").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<rgb( 1 , 2 , 3  )>",
                [Change::Foreground(Color::ColorRgb(ColorRgb {
                    r: 1,
                    g: 2,
                    b: 3
                }))]
            )
        );

        let tag = color_tag.parse_peek("<  #102030 >").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<  #102030 >",
                [Change::Foreground(Color::ColorRgb(ColorRgb {
                    r: 16,
                    g: 32,
                    b: 48
                }))]
            )
        );
    }

    #[test]
    fn spaces_in_tag() {
        let tag = color_tag.parse_peek("<s  >").unwrap().1;
        assert_eq!(tag, open_tag!("<s  >", [Change::Bold]));

        let tag = color_tag.parse_peek("<  s>").unwrap().1;
        assert_eq!(tag, open_tag!("<  s>", [Change::Bold]));

        let tag = color_tag.parse_peek("<  s   > ...").unwrap().1;
        assert_eq!(tag, open_tag!("<  s   >", [Change::Bold]));

        let tag = color_tag.parse_peek("<  s  ,   \t y!>...").unwrap().1;
        assert_eq!(
            tag,
            open_tag!(
                "<  s  ,   \t y!>",
                [Change::Bold, Change::Foreground(color16!(Yellow, Bright)),]
            )
        );
    }

    #[test]
    fn empty_tag_is_err() {
        assert!(color_tag.parse_peek("<>").is_err());
        assert!(color_tag.parse_peek("<  >").is_err());
    }
}
