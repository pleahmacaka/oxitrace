// ported from: datastructures/IdentifierType.java

use crate::indent_file_writer::IndentFileWriter;

pub struct IdentifierType {
    string_quote: String,
    reserved_chars: &'static [&'static str],
}

impl IdentifierType {
    pub fn new(reserved_chars: &'static [&'static str], string_quote: &str) -> IdentifierType {
        IdentifierType {
            string_quote: string_quote.to_string(),
            reserved_chars,
        }
    }

    pub fn write(&self, name: &str, file: &mut IndentFileWriter) {
        let mut name = name;

        while name.len() >= 2 && name.starts_with('"') && name.ends_with('"') {
            name = &name[1..name.len() - 1];
        }

        let name = name.replace(&self.string_quote, "");
        let mut need_quotes = name.is_empty()
            || self.reserved_chars.iter().any(|c| name.contains(c))
            || name.bytes().any(|b| b == 0 || b >= 0x80);

        if !need_quotes {
            let rest = name.strip_prefix('-').unwrap_or(&name);

            need_quotes =
                rest.starts_with(|c: char| c.is_ascii_digit()) && !rest.contains(['\n', '\r']);
        }

        if need_quotes {
            file.write(&self.string_quote);
            file.write(&name);
            file.write(&self.string_quote);
        } else {
            file.write(&name);
        }
    }
}
