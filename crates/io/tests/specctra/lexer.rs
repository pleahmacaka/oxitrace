use std::fs;
use std::path::{Path, PathBuf};

use oxitrace_io::{Keyword, LexState, Lexer, Token};

fn vendor() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../vendor/freerouting")
}

fn collect_dsn(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();

        if path.is_dir() {
            collect_dsn(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dsn"))
        {
            out.push(path);
        }
    }
}

fn encode(token: &Token) -> String {
    match token {
        Token::Keyword(k) => format!("K {}", k.name()),
        Token::Int(i) => format!("I {i}"),
        Token::Double(d) => format!("D {:x}", d.to_bits()),
        Token::Str(s) => format!(
            "S {}",
            s.replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        ),
        Token::Eof => unreachable!(),
    }
}

fn dump(text: &[u8]) -> Vec<String> {
    let mut lexer = Lexer::from_bytes(text);
    let mut lines = Vec::new();

    loop {
        match lexer.next_token() {
            Ok(Token::Eof) => return lines,
            Ok(token) => lines.push(encode(&token)),
            Err(_) => {
                lines.push("E NumberFormatException".to_string());

                return lines;
            }
        }
    }
}

fn tokens(text: &str) -> Vec<Token> {
    let mut lexer = Lexer::new(text);
    let mut result = Vec::new();

    loop {
        match lexer.next_token().unwrap() {
            Token::Eof => return result,
            token => result.push(token),
        }
    }
}

fn s(text: &str) -> Token {
    Token::Str(text.to_string())
}

fn k(keyword: Keyword) -> Token {
    Token::Keyword(keyword)
}

#[test]
fn every_fixture_lexes_to_eof() {
    let mut boards = Vec::new();

    for dir in ["fixtures", "examples"] {
        collect_dsn(&vendor().join(dir), &mut boards);
    }

    assert!(boards.len() > 200);

    for board in &boards {
        let mut lexer = Lexer::from_bytes(&fs::read(board).unwrap());

        while lexer
            .next_token()
            .unwrap_or_else(|e| panic!("{}: {e}", board.display()))
            != Token::Eof
        {}
    }
}

#[test]
#[ignore = "needs DSN_TOKEN_ORACLE from xtask/java/DsnTokenOracle.java"]
fn token_streams_match_freerouting() {
    let oracle = PathBuf::from(std::env::var_os("DSN_TOKEN_ORACLE").expect("DSN_TOKEN_ORACLE"));

    let mut boards = Vec::new();
    collect_dsn(&vendor(), &mut boards);
    let mut mismatches = Vec::new();

    for board in &boards {
        let relative = board.strip_prefix(vendor()).unwrap();
        let expected_path = oracle.join(format!("{}.tokens", relative.display()));
        let expected = fs::read_to_string(&expected_path).unwrap();
        let expected: Vec<&str> = expected.lines().collect();
        let actual = dump(&fs::read(board).unwrap());

        if let Some(i) = (0..expected.len().max(actual.len()))
            .find(|&i| expected.get(i).copied() != actual.get(i).map(String::as_str))
        {
            mismatches.push(format!(
                "{} token {i}: expected {:?}, actual {:?}",
                relative.display(),
                expected.get(i),
                actual.get(i)
            ));
        }
    }

    assert!(
        mismatches.is_empty(),
        "{} of {} boards differ:\n{}",
        mismatches.len(),
        boards.len(),
        mismatches.join("\n")
    );
}

#[test]
fn keywords_are_case_insensitive_and_switch_state() {
    assert_eq!(
        tokens("(PCB my_board) (layer 123) (net 1.5)"),
        vec![
            k(Keyword::OpenBracket),
            k(Keyword::PcbScope),
            s("my_board"),
            k(Keyword::ClosedBracket),
            k(Keyword::OpenBracket),
            k(Keyword::Layer),
            s("123"),
            k(Keyword::ClosedBracket),
            k(Keyword::OpenBracket),
            k(Keyword::Net),
            s("1.5"),
            k(Keyword::ClosedBracket),
        ]
    );
}

#[test]
fn generated_table_accepts_both_spellings() {
    assert_eq!(
        tokens(
            "prefered_direction PREFERRED_DIRECTION preferred_directionx generated_by_freeroute circ (path"
        ),
        vec![
            k(Keyword::PreferredDirection),
            k(Keyword::PreferredDirection),
            s("preferred_directionx"),
            k(Keyword::GeneratedByFreerouting),
            k(Keyword::Circle),
            k(Keyword::OpenBracket),
            k(Keyword::PolygonPath),
        ]
    );
}

#[test]
fn numbers_follow_longest_match() {
    assert_eq!(
        tokens("12 -0 +5 007 1.5 1e05 1.5e+3 12.abc 5mm"),
        vec![
            Token::Int(12),
            Token::Int(0),
            Token::Int(5),
            Token::Double(7.0),
            Token::Double(1.5),
            Token::Double(1e5),
            Token::Double(1500.0),
            Token::Int(12),
            s(".abc"),
            Token::Int(5),
            s("mm"),
        ]
    );
    assert!(Lexer::new("82306120029").next_token().is_err());
}

#[test]
fn quotes_strings_and_comments() {
    assert_eq!(
        tokens("x \"a b\\c\" 'q \"w' a\"b # note\n/* c */ /*x*/ /**/ y"),
        vec![
            s("x"),
            s("a b\\c"),
            s("q \"w"),
            s("a\"b"),
            s("/*x*/"),
            s("/**/"),
            s("y"),
        ]
    );
}

#[test]
fn string_quote_reads_the_quote_char_as_identifier() {
    assert_eq!(
        tokens("(string_quote \") (host_cad \"KiCad's Pcbnew\")"),
        vec![
            k(Keyword::OpenBracket),
            k(Keyword::StringQuote),
            s("\""),
            k(Keyword::ClosedBracket),
            k(Keyword::OpenBracket),
            k(Keyword::HostCad),
            s("KiCad's Pcbnew"),
            k(Keyword::ClosedBracket),
        ]
    );
}

#[test]
fn layer_name_state_and_yytext() {
    let mut lexer = Lexer::new("polygon PCB 0 1 2");

    assert_eq!(lexer.next_token().unwrap(), k(Keyword::Polygon));
    assert_eq!(lexer.state(), LexState::LayerName);
    assert_eq!(lexer.next_token().unwrap(), k(Keyword::PcbScope));
    assert_eq!(lexer.yytext(), "PCB");
    assert_eq!(lexer.state(), LexState::Initial);
}

#[test]
fn next_string_handles_pin_references() {
    let mut lexer = Lexer::new(" U1-5 \"R 2\"-3)");

    assert_eq!(lexer.next_string_with(true, '-'), "U1");
    lexer.yybegin(LexState::SpecChar);
    assert_eq!(lexer.next_token().unwrap(), s("-"));
    assert_eq!(lexer.next_string_ignoring_newline(), "5");
    assert_eq!(lexer.next_string_with(true, '-'), "R 2");
    assert_eq!(lexer.next_string_with(true, '-'), "3");
    assert_eq!(lexer.next_token().unwrap(), k(Keyword::ClosedBracket));
}

#[test]
fn next_string_list_and_double() {
    let mut lexer = Lexer::new(" a b\n c) 1,250.5x)");

    assert_eq!(lexer.next_string_list(), vec!["a", "b", "c"]);
    assert!(lexer.next_closing_bracket().unwrap());
    assert_eq!(lexer.next_double(), Some(1250.5));
}

#[test]
fn next_double_follows_java_number_format() {
    let double = |text: &str| Lexer::new(text).next_double();

    assert_eq!(double("-0").map(f64::to_bits), Some((-0.0f64).to_bits()));
    assert_eq!(double(".5"), Some(0.5));
    assert_eq!(double("1,2,3"), Some(123.0));
    assert_eq!(double("+4"), None);
    assert!(double("NaN").is_some_and(f64::is_nan));
    assert_eq!(double("abc"), None);
    assert_eq!(double("1e400"), None);
    assert_eq!(double("2.5E1"), Some(25.0));
}
