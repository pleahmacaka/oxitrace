// ported from: datastructures/IndentFileWriter.java

const INDENT_STRING: &str = "  ";

#[derive(Default)]
pub struct IndentFileWriter {
    out: String,
    current_indent_level: usize,
}

impl IndentFileWriter {
    pub fn new() -> IndentFileWriter {
        IndentFileWriter::default()
    }

    pub fn write(&mut self, text: &str) {
        self.out.push_str(text);
    }

    pub fn start_scope_with(&mut self, new_line: bool) {
        if new_line {
            self.new_line();
        }

        self.out.push('(');
        self.current_indent_level += 1;
    }

    pub fn start_scope(&mut self) {
        self.start_scope_with(true);
    }

    pub fn end_scope(&mut self) {
        self.current_indent_level = self.current_indent_level.saturating_sub(1);
        self.new_line();
        self.out.push(')');
    }

    pub fn new_line(&mut self) {
        self.out.push('\n');

        for _ in 0..self.current_indent_level {
            self.out.push_str(INDENT_STRING);
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.out.into_bytes()
    }
}
