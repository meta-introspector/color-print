use winnow::{
    ascii::{alpha1, multispace0},
    combinator::{delimited, opt, preceded},
    error::{ErrMode, ErrorKind},
    stream::Stream as _,
    Parser,
};

use super::{Error, ErrorDetail, Input, Result};

/// Transforms an error into a failure, while adding a message in the error detail.
pub fn with_failure_message<'a, V>(
    mut parser: impl Parser<Input<'a>, V, Error<'a>>,
    message: &'a str,
) -> impl Parser<Input<'a>, V, Error<'a>> {
    move |input: &mut Input<'a>| {
        parser
            .parse_next(input)
            .map_err(|nom_err: ErrMode<Error>| match nom_err {
                ErrMode::Backtrack(e) => {
                    ErrMode::Cut(e.with_detail(ErrorDetail::new(input, message)))
                }
                e => e,
            })
    }
}

/// Checks if the first parser succeeds, then parses the input with the second parser. If an error
/// is encountered with the second parser, then a failure message is thrown.
pub fn check_parser_before_failure<'a, CV, PV>(
    mut check_parser: impl Parser<Input<'a>, CV, Error<'a>>,
    mut parser: impl Parser<Input<'a>, PV, Error<'a>>,
    failure_msg: &'a str,
) -> impl Parser<Input<'a>, PV, Error<'a>> {
    move |input: &mut Input<'a>| {
        let start = input.checkpoint();
        check_parser.parse_next(input)?;
        input.reset(&start);
        with_failure_message(parser.by_ref(), failure_msg).parse_next(input)
    }
}

/// Creates a parser which accpets spaces around the original parsed input.
pub fn spaced<'a, V>(
    parser: impl Parser<Input<'a>, V, Error<'a>>,
) -> impl Parser<Input<'a>, V, Error<'a>> {
    delimited(multispace0, parser, multispace0)
}

/// Creates a parser which makes the parser optional and returns true if the parse was successful.
pub fn is_present<'a, V>(
    parser: impl Parser<Input<'a>, V, Error<'a>>,
) -> impl Parser<Input<'a>, bool, Error<'a>> {
    opt(parser).map(|v| v.is_some())
}

/// Creates a parser which parses a function call.
pub fn function<'a, PV>(
    word_parser: impl Parser<Input<'a>, &'a str, Error<'a>>,
    parser: impl Parser<Input<'a>, PV, Error<'a>>,
) -> impl Parser<Input<'a>, PV, Error<'a>> {
    preceded(
        word_parser,
        delimited(
            with_failure_message(spaced("("), "Missing opening brace"),
            parser,
            with_failure_message(spaced(")"), "Missing closing brace"),
        ),
    )
}

/// Parses an uppercase word.
pub fn uppercase_word<'a>(input: &mut Input<'a>) -> Result<'a, &'a str> {
    let word = alpha1.parse_next(input)?;
    if word.chars().all(|c| c.is_ascii_uppercase()) {
        Ok(word)
    } else {
        Err(ErrMode::Backtrack(Error::new(
            input,
            ErrorKind::Slice,
            None,
        )))
    }
}

/// Parses a lowercase word.
pub fn lowercase_word<'a>(input: &mut Input<'a>) -> Result<'a, &'a str> {
    let word = alpha1.parse_next(input)?;
    if word.chars().all(|c| c.is_ascii_lowercase()) {
        Ok(word)
    } else {
        Err(ErrMode::Backtrack(Error::new(
            input,
            ErrorKind::Slice,
            None,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uppercase_word() {
        let input = "foo";
        assert!(uppercase_word.parse_peek(input).is_err());
        let input = "FOOfoo";
        assert!(uppercase_word.parse_peek(input).is_err());
        let input = "FOO";
        assert!(uppercase_word.parse_peek(input).is_ok());
        let input = "FOO;;";
        assert!(uppercase_word.parse_peek(input).is_ok());
    }
}
