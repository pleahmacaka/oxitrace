// ported from: io/specctra/parser/Resolution.java

use oxitrace_board::structure::Unit;

use crate::DsnError;
use crate::indent_file_writer::IndentFileWriter;
use crate::keyword::Keyword;
use crate::lexer::Token;
use crate::read_scope_parameter::ReadScopeParameter;

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let Token::Str(unit_name) = p.lexer.next_token()? else {
        return Ok(false);
    };
    let Some(unit) = Unit::from_string(&unit_name) else {
        return Ok(false);
    };
    p.unit = unit;

    let Token::Int(resolution) = p.lexer.next_token()? else {
        return Ok(false);
    };
    p.resolution = resolution;

    Ok(p.lexer.next_token()?.is(Keyword::ClosedBracket))
}

pub fn write_scope(file: &mut IndentFileWriter, unit: Unit, resolution: i32) {
    file.new_line();
    file.write(&format!("(resolution {unit} {resolution})"));
}
