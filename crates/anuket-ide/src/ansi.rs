//! Streaming ANSI/VT terminal screen model.
//!
//! Parses raw PTY bytes (including UTF-8 split across reads) into a fixed
//! grid of styled cells plus scrollback. Supports SGR colours (16/256/RGB,
//! bold/dim/italic/underline/inverse), cursor movement, erase, insert/delete,
//! scroll regions, alternate screen, OSC window titles, carriage-return
//! overwrite for progress bars, tabs, wide characters and bracketed-paste
//! mode tracking.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsiColor {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl AnsiColor {
    /// RGB for indexed colours when a 16-entry base palette is supplied;
    /// 16..=255 use the standard xterm cube/grayscale.
    pub fn resolve_rgb(&self, base: &[[u8; 3]; 16]) -> (u8, u8, u8) {
        match *self {
            AnsiColor::Default => (220, 223, 228),
            AnsiColor::Rgb(r, g, b) => (r, g, b),
            AnsiColor::Indexed(index) => match index {
                0..=15 => {
                    let [r, g, b] = base[index as usize];
                    (r, g, b)
                }
                16..=231 => {
                    let n = index - 16;
                    let r = n / 36;
                    let g = (n % 36) / 6;
                    let b = n % 6;
                    let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                    (level(r), level(g), level(b))
                }
                232..=255 => {
                    let v = 8 + (index - 232) * 10;
                    (v, v, v)
                }
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnsiSpan {
    pub text: String,
    pub fg: AnsiColor,
    pub bg: AnsiColor,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnsiLine {
    pub spans: Vec<AnsiSpan>,
}

impl AnsiLine {
    pub fn plain(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            out.push_str(&span.text);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty() || self.spans.iter().all(|s| s.text.is_empty())
    }

    pub fn char_len(&self) -> usize {
        self.spans.iter().map(|s| s.text.chars().count()).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellStyle {
    fg: AnsiColor,
    bg: AnsiColor,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}

impl Default for CellStyle {
    fn default() -> Self {
        Self {
            fg: AnsiColor::Default,
            bg: AnsiColor::Default,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            inverse: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    ch: char,
    style: CellStyle,
}

impl Cell {
    fn blank(style: CellStyle) -> Self {
        Self {
            ch: ' ',
            style: CellStyle {
                fg: AnsiColor::Default,
                bg: style.bg,
                ..CellStyle::default()
            },
        }
    }

    fn default_blank() -> Self {
        Self {
            ch: ' ',
            style: CellStyle::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseState {
    Ground,
    Escape,
    Charset,
    Csi,
    Osc,
    OscEscape,
    Dcs,
    DcsEscape,
}

#[derive(Debug, Clone)]
struct Parser {
    state: ParseState,
    params: String,
    osc: String,
    pending_utf8: Vec<u8>,
}

impl Default for Parser {
    fn default() -> Self {
        Self {
            state: ParseState::Ground,
            params: String::new(),
            osc: String::new(),
            pending_utf8: Vec::new(),
        }
    }
}

/// Terminal screen model fed with raw bytes from a PTY.
#[derive(Debug, Clone)]
pub struct TerminalScreen {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<Cell>>,
    scrollback: Vec<AnsiLine>,
    pub max_scrollback: usize,
    cursor_row: usize,
    cursor_col: usize,
    saved_cursor: (usize, usize),
    style: CellStyle,
    scroll_top: usize,
    scroll_bottom: usize,
    parser: Parser,
    pub cursor_visible: bool,
    pub title: Option<String>,
    pub bell_count: u64,
    pub bracketed_paste: bool,
    alternate: bool,
    saved_main: Option<(Vec<Vec<Cell>>, usize, usize)>,
    last_printed: Option<char>,
}

impl TerminalScreen {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cells: vec![vec![Cell::default_blank(); cols]; rows],
            scrollback: Vec::new(),
            max_scrollback: 2000,
            cursor_row: 0,
            cursor_col: 0,
            saved_cursor: (0, 0),
            style: CellStyle::default(),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            parser: Parser::default(),
            cursor_visible: true,
            title: None,
            bell_count: 0,
            bracketed_paste: false,
            alternate: false,
            saved_main: None,
            last_printed: None,
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_row, self.cursor_col)
    }

    pub fn scrollback(&self) -> &[AnsiLine] {
        &self.scrollback
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.pending_utf8.extend_from_slice(bytes);
        while let Some(ch) = next_utf8_char(&mut self.parser.pending_utf8) {
            self.handle_char(ch);
        }
    }

    pub fn feed_str(&mut self, text: &str) {
        self.feed(text.as_bytes());
    }

    pub fn reset(&mut self) {
        self.cells = vec![vec![Cell::default_blank(); self.cols]; self.rows];
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.saved_cursor = (0, 0);
        self.style = CellStyle::default();
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.alternate = false;
        self.saved_main = None;
        self.parser = Parser::default();
        self.cursor_visible = true;
        self.bracketed_paste = false;
    }

    pub fn clear(&mut self) {
        self.cells = vec![vec![Cell::default_blank(); self.cols]; self.rows];
        self.cursor_row = 0;
        self.cursor_col = 0;
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        // Reflow is intentionally simple: keep column content, pad/crop rows.
        let mut new_cells = vec![vec![Cell::default_blank(); cols]; rows];
        for (row_idx, row) in self.cells.iter().take(rows).enumerate() {
            for (col_idx, cell) in row.iter().take(cols).enumerate() {
                new_cells[row_idx][col_idx] = *cell;
            }
        }
        self.cells = new_cells;
        self.cols = cols;
        self.rows = rows;
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.cursor_row = self.cursor_row.min(rows - 1);
        self.cursor_col = self.cursor_col.min(cols - 1);
    }

    /// Visible rows (styled spans, trailing default blanks trimmed).
    pub fn lines(&self) -> Vec<AnsiLine> {
        self.cells.iter().map(|row| row_to_line(row)).collect()
    }

    /// Scrollback followed by visible rows.
    pub fn all_lines(&self) -> Vec<AnsiLine> {
        let mut out = self.scrollback.clone();
        out.extend(self.lines());
        out
    }

    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for (idx, line) in self.lines().iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            out.push_str(&line.plain());
        }
        out.trim_end().to_string()
    }

    /// Recent history (scrollback + visible) for copy/search/export.
    pub fn history_text(&self, max_lines: usize) -> String {
        let all = self.all_lines();
        let start = all.len().saturating_sub(max_lines.max(1));
        let mut out = String::new();
        for (idx, line) in all[start..].iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            out.push_str(&line.plain());
        }
        out.trim_end().to_string()
    }

    // ------------------------------------------------------------------ parser

    fn handle_char(&mut self, ch: char) {
        match self.parser.state {
            ParseState::Ground => self.handle_ground(ch),
            ParseState::Escape => self.handle_escape(ch),
            ParseState::Charset => {
                self.parser.state = ParseState::Ground;
            }
            ParseState::Csi => self.handle_csi_char(ch),
            ParseState::Osc => match ch {
                '\x07' => {
                    self.finish_osc();
                    self.parser.state = ParseState::Ground;
                }
                '\x1b' => self.parser.state = ParseState::OscEscape,
                '\x18' | '\x1a' => {
                    self.parser.osc.clear();
                    self.parser.state = ParseState::Ground;
                }
                _ => {
                    if self.parser.osc.len() < 4096 && ch != '\0' {
                        self.parser.osc.push(ch);
                    }
                }
            },
            ParseState::OscEscape => {
                if ch == '\\' {
                    self.finish_osc();
                    self.parser.state = ParseState::Ground;
                } else {
                    // Not a string terminator: abort OSC and reprocess as escape.
                    self.parser.osc.clear();
                    self.parser.state = ParseState::Escape;
                    self.handle_escape(ch);
                }
            }
            ParseState::Dcs => match ch {
                '\x07' => self.parser.state = ParseState::Ground,
                '\x1b' => self.parser.state = ParseState::DcsEscape,
                _ => {}
            },
            ParseState::DcsEscape => {
                if ch == '\\' {
                    self.parser.state = ParseState::Ground;
                } else {
                    self.parser.state = ParseState::Escape;
                    self.handle_escape(ch);
                }
            }
        }
    }

    fn handle_ground(&mut self, ch: char) {
        match ch {
            '\x1b' => {
                self.parser.state = ParseState::Escape;
                self.parser.params.clear();
            }
            '\r' => self.cursor_col = 0,
            '\n' | '\x0b' | '\x0c' => self.linefeed(),
            '\x08' => self.cursor_col = self.cursor_col.saturating_sub(1),
            '\t' => {
                let next = (self.cursor_col / 8 + 1) * 8;
                self.cursor_col = next.min(self.cols.saturating_sub(1));
            }
            '\x07' => self.bell_count += 1,
            '\0' => {}
            ch if ch.is_control() => {}
            ch => self.put_char(ch),
        }
    }

    fn handle_escape(&mut self, ch: char) {
        self.parser.state = ParseState::Ground;
        match ch {
            '[' => {
                self.parser.state = ParseState::Csi;
                self.parser.params.clear();
            }
            ']' => {
                self.parser.state = ParseState::Osc;
                self.parser.osc.clear();
            }
            '(' | ')' | '*' | '+' | '-' | '.' | '/' | '#' | '%' => {
                self.parser.state = ParseState::Charset;
            }
            'P' | '^' | '_' | 'X' => {
                self.parser.state = ParseState::Dcs;
            }
            '7' => self.saved_cursor = (self.cursor_row, self.cursor_col),
            '8' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
            }
            'D' => self.linefeed(),
            'E' => {
                self.cursor_col = 0;
                self.linefeed();
            }
            'M' => self.reverse_index(),
            'c' => self.reset(),
            '=' | '>' | '<' | '\\' | '~' => {}
            _ => {}
        }
    }

    fn handle_csi_char(&mut self, ch: char) {
        match ch {
            '0'..='9' | ';' | '?' | ':' | '>' | '<' | '=' | '!' | '"' | '\'' | '$' | ' ' => {
                if self.parser.params.len() < 256 {
                    self.parser.params.push(ch);
                }
            }
            '\x1b' => {
                self.parser.state = ParseState::Escape;
                self.parser.params.clear();
            }
            '\x18' | '\x1a' => {
                self.parser.params.clear();
                self.parser.state = ParseState::Ground;
            }
            '@'..='~' => {
                let params = std::mem::take(&mut self.parser.params);
                self.parser.state = ParseState::Ground;
                self.execute_csi(ch, &params);
            }
            _ => {
                // Invalid byte cancels the sequence.
                self.parser.params.clear();
                self.parser.state = ParseState::Ground;
            }
        }
    }

    fn finish_osc(&mut self) {
        let osc = std::mem::take(&mut self.parser.osc);
        let mut parts = osc.splitn(2, ';');
        let code = parts.next().unwrap_or("");
        let value = parts.next().unwrap_or("");
        if matches!(code, "0" | "2") && !value.is_empty() {
            self.title = Some(value.chars().take(160).collect());
        }
    }

    // --------------------------------------------------------- CSI execution

    fn execute_csi(&mut self, final_char: char, raw: &str) {
        let private = raw.starts_with('?');
        let body = if private { &raw[1..] } else { raw };
        // Strip any secondary prefix characters that are not numeric params.
        let params: Vec<i32> = body
            .split(';')
            .map(|part| part.trim().parse::<i32>().unwrap_or(0))
            .collect();
        let param = |idx: usize, default: i32| -> i32 {
            params
                .get(idx)
                .copied()
                .filter(|v| *v != 0)
                .unwrap_or(default)
        };

        if private {
            match final_char {
                'h' => {
                    for p in params.iter().filter(|p| **p != 0) {
                        self.set_private_mode(*p, true);
                    }
                }
                'l' => {
                    for p in params.iter().filter(|p| **p != 0) {
                        self.set_private_mode(*p, false);
                    }
                }
                'J' => self.erase_display(params.first().copied().unwrap_or(0)),
                'K' => self.erase_line(params.first().copied().unwrap_or(0)),
                _ => {}
            }
            return;
        }

        match final_char {
            'A' => self.cursor_row = self.cursor_row.saturating_sub(param(0, 1) as usize),
            'B' => {
                self.cursor_row = (self.cursor_row + param(0, 1) as usize).min(self.rows - 1);
            }
            'C' => {
                self.cursor_col = (self.cursor_col + param(0, 1) as usize).min(self.cols - 1);
            }
            'D' => self.cursor_col = self.cursor_col.saturating_sub(param(0, 1) as usize),
            'E' => {
                self.cursor_row = (self.cursor_row + param(0, 1) as usize).min(self.rows - 1);
                self.cursor_col = 0;
            }
            'F' => {
                self.cursor_row = self.cursor_row.saturating_sub(param(0, 1) as usize);
                self.cursor_col = 0;
            }
            'G' | '`' => {
                self.cursor_col = (param(0, 1) as usize).saturating_sub(1).min(self.cols - 1);
            }
            'd' => {
                self.cursor_row = (param(0, 1) as usize).saturating_sub(1).min(self.rows - 1);
            }
            'H' | 'f' => {
                let row = (param(0, 1) as usize).saturating_sub(1).min(self.rows - 1);
                let col = (param(1, 1) as usize).saturating_sub(1).min(self.cols - 1);
                self.cursor_row = row;
                self.cursor_col = col;
            }
            'J' => self.erase_display(params.first().copied().unwrap_or(0)),
            'K' => self.erase_line(params.first().copied().unwrap_or(0)),
            'L' => self.insert_lines(param(0, 1) as usize),
            'M' => self.delete_lines(param(0, 1) as usize),
            'P' => self.delete_chars(param(0, 1) as usize),
            '@' => self.insert_chars(param(0, 1) as usize),
            'X' => self.erase_chars(param(0, 1) as usize),
            'S' => self.scroll_up_region(param(0, 1) as usize),
            'T' => self.scroll_down_region(param(0, 1) as usize),
            'r' => {
                let top = (param(0, 1) as usize).saturating_sub(1).min(self.rows - 1);
                let bottom = (param(1, self.rows as i32) as usize)
                    .saturating_sub(1)
                    .min(self.rows - 1);
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                } else {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                }
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            's' => self.saved_cursor = (self.cursor_row, self.cursor_col),
            'u' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
            }
            'm' => self.apply_sgr(&params, raw),
            'b' => {
                if let Some(ch) = self.last_printed {
                    let count = param(0, 1).max(1) as usize;
                    for _ in 0..count.min(4096) {
                        self.put_char(ch);
                    }
                }
            }
            'n' | 'c' | 't' | 'q' | 'h' | 'l' | 'g' | 'p' => {}
            _ => {}
        }
    }

    fn set_private_mode(&mut self, mode: i32, enable: bool) {
        match mode {
            25 => self.cursor_visible = enable,
            1049 | 1047 | 47 => {
                if enable && !self.alternate {
                    self.saved_main = Some((self.cells.clone(), self.cursor_row, self.cursor_col));
                    self.cells = vec![vec![Cell::default_blank(); self.cols]; self.rows];
                    self.cursor_row = 0;
                    self.cursor_col = 0;
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                    self.alternate = true;
                } else if !enable && self.alternate {
                    if let Some((cells, row, col)) = self.saved_main.take() {
                        self.cells = cells;
                        self.cursor_row = row.min(self.rows - 1);
                        self.cursor_col = col.min(self.cols - 1);
                    }
                    self.alternate = false;
                }
            }
            2004 => self.bracketed_paste = enable,
            _ => {}
        }
    }

    fn apply_sgr(&mut self, params: &[i32], raw: &str) {
        // Sub-parameters separated by ':' inside extended colour specs are
        // handled by the colon-aware parser below.
        if raw.contains(':') {
            // Split on ';' first, then handle colon groups like 38:2::r:g:b.
            let groups: Vec<&str> = raw.split(';').collect();
            let mut idx = 0usize;
            while idx < groups.len() {
                let group = groups[idx];
                if group.contains(':') {
                    let parts: Vec<&str> = group.split(':').collect();
                    let code = parts.first().and_then(|p| p.parse::<i32>().ok()).unwrap_or(0);
                    if matches!(code, 38 | 48) {
                        let is_fg = code == 38;
                        let nums: Vec<i32> = parts[1..]
                            .iter()
                            .filter(|p| !p.is_empty())
                            .filter_map(|p| p.parse::<i32>().ok())
                            .collect();
                        if nums.first() == Some(&5) {
                            if let Some(n) = nums.get(1) {
                                let color = AnsiColor::Indexed((*n).clamp(0, 255) as u8);
                                if is_fg {
                                    self.style.fg = color;
                                } else {
                                    self.style.bg = color;
                                }
                            }
                        } else if nums.first() == Some(&2) && nums.len() >= 4 {
                            let color = AnsiColor::Rgb(
                                nums[1].clamp(0, 255) as u8,
                                nums[2].clamp(0, 255) as u8,
                                nums[3].clamp(0, 255) as u8,
                            );
                            if is_fg {
                                self.style.fg = color;
                            } else {
                                self.style.bg = color;
                            }
                        }
                    } else {
                        self.apply_sgr_code(code);
                    }
                } else if let Ok(code) = group.parse::<i32>() {
                    self.apply_sgr_code(code);
                }
                idx += 1;
            }
            return;
        }
        let _ = raw;
        let mut idx = 0usize;
        while idx < params.len() {
            let code = params[idx];
            match code {
                38 | 48 => {
                    let is_fg = code == 38;
                    match params.get(idx + 1).copied() {
                        Some(5) => {
                            let n = params.get(idx + 2).copied().unwrap_or(0).clamp(0, 255) as u8;
                            let color = AnsiColor::Indexed(n);
                            if is_fg {
                                self.style.fg = color;
                            } else {
                                self.style.bg = color;
                            }
                            idx += 3;
                            continue;
                        }
                        Some(2) => {
                            let r = params.get(idx + 2).copied().unwrap_or(0).clamp(0, 255) as u8;
                            let g = params.get(idx + 3).copied().unwrap_or(0).clamp(0, 255) as u8;
                            let b = params.get(idx + 4).copied().unwrap_or(0).clamp(0, 255) as u8;
                            let color = AnsiColor::Rgb(r, g, b);
                            if is_fg {
                                self.style.fg = color;
                            } else {
                                self.style.bg = color;
                            }
                            idx += 5;
                            continue;
                        }
                        _ => {}
                    }
                }
                _ => self.apply_sgr_code(code),
            }
            idx += 1;
        }
    }

    fn apply_sgr_code(&mut self, code: i32) {
        match code {
            0 => self.style = CellStyle::default(),
            1 => self.style.bold = true,
            2 => self.style.dim = true,
            3 => self.style.italic = true,
            4 => self.style.underline = true,
            7 => self.style.inverse = true,
            21 | 22 => {
                if code == 22 {
                    self.style.bold = false;
                    self.style.dim = false;
                }
            }
            23 => self.style.italic = false,
            24 => self.style.underline = false,
            27 => self.style.inverse = false,
            30..=37 => self.style.fg = AnsiColor::Indexed((code - 30) as u8),
            39 => self.style.fg = AnsiColor::Default,
            40..=47 => self.style.bg = AnsiColor::Indexed((code - 40) as u8),
            49 => self.style.bg = AnsiColor::Default,
            90..=97 => self.style.fg = AnsiColor::Indexed(8 + (code - 90) as u8),
            100..=107 => self.style.bg = AnsiColor::Indexed(8 + (code - 100) as u8),
            _ => {}
        }
    }

    // -------------------------------------------------------- screen operations

    fn put_char(&mut self, ch: char) {
        let width = char_width(ch);
        if width == 0 {
            return;
        }
        if self.cursor_col >= self.cols {
            self.wrap_line();
        }
        if width == 2 && self.cursor_col + 2 > self.cols {
            // Wide char does not fit on the last column: pad and wrap.
            if self.cursor_col < self.cols {
                self.cells[self.cursor_row][self.cursor_col] = Cell {
                    ch: ' ',
                    style: self.style,
                };
            }
            self.cursor_col = self.cols;
            self.wrap_line();
            if self.cols < 2 {
                return;
            }
        }
        let row = self.cursor_row;
        let col = self.cursor_col;
        self.cells[row][col] = Cell {
            ch,
            style: self.style,
        };
        if width == 2 && col + 1 < self.cols {
            self.cells[row][col + 1] = Cell {
                ch: '\0',
                style: self.style,
            };
        }
        self.cursor_col = (col + width).min(self.cols);
        self.last_printed = Some(ch);
    }

    fn wrap_line(&mut self) {
        self.cursor_col = 0;
        self.linefeed();
    }

    fn linefeed(&mut self) {
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cursor_row == self.scroll_top {
            self.scroll_down_region(1);
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
    }

    fn scroll_up_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1).max(top);
        for _ in 0..count.min(self.rows) {
            let removed = self.cells.remove(top);
            if top == 0 && !self.alternate {
                self.push_scrollback(removed);
            }
            self.cells.insert(bottom, vec![Cell::default_blank(); self.cols]);
        }
    }

    fn scroll_down_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1).max(top);
        for _ in 0..count.min(self.rows) {
            self.cells.remove(bottom);
            self.cells
                .insert(top, vec![Cell::default_blank(); self.cols]);
        }
    }

    fn push_scrollback(&mut self, row: Vec<Cell>) {
        let line = row_to_line(&row);
        self.scrollback.push(line);
        if self.scrollback.len() > self.max_scrollback {
            let excess = self.scrollback.len() - self.max_scrollback;
            self.scrollback.drain(0..excess);
        }
    }

    fn erase_display(&mut self, mode: i32) {
        let blank = Cell::blank(self.style);
        match mode {
            0 => {
                for col in self.cursor_col..self.cols {
                    self.cells[self.cursor_row][col] = blank;
                }
                for row in (self.cursor_row + 1)..self.rows {
                    for col in 0..self.cols {
                        self.cells[row][col] = blank;
                    }
                }
            }
            1 => {
                for row in 0..self.cursor_row {
                    for col in 0..self.cols {
                        self.cells[row][col] = blank;
                    }
                }
                for col in 0..=self.cursor_col.min(self.cols - 1) {
                    self.cells[self.cursor_row][col] = blank;
                }
            }
            2 => {
                for row in 0..self.rows {
                    for col in 0..self.cols {
                        self.cells[row][col] = Cell::default_blank();
                    }
                }
            }
            3 => {
                self.scrollback.clear();
                for row in 0..self.rows {
                    for col in 0..self.cols {
                        self.cells[row][col] = Cell::default_blank();
                    }
                }
            }
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: i32) {
        let blank = Cell::blank(self.style);
        let row = self.cursor_row;
        match mode {
            0 => {
                for col in self.cursor_col..self.cols {
                    self.cells[row][col] = blank;
                }
            }
            1 => {
                for col in 0..=self.cursor_col.min(self.cols - 1) {
                    self.cells[row][col] = blank;
                }
            }
            2 => {
                for col in 0..self.cols {
                    self.cells[row][col] = Cell::default_blank();
                }
            }
            _ => {}
        }
    }

    fn insert_lines(&mut self, count: usize) {
        let row = self.cursor_row;
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        for _ in 0..count.min(self.rows) {
            self.cells.remove(self.scroll_bottom);
            self.cells
                .insert(row, vec![Cell::default_blank(); self.cols]);
        }
        self.cursor_col = 0;
    }

    fn delete_lines(&mut self, count: usize) {
        let row = self.cursor_row;
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        for _ in 0..count.min(self.rows) {
            self.cells.remove(row);
            self.cells
                .insert(self.scroll_bottom, vec![Cell::default_blank(); self.cols]);
        }
        self.cursor_col = 0;
    }

    fn delete_chars(&mut self, count: usize) {
        let row = self.cursor_row;
        let start = self.cursor_col.min(self.cols);
        let end = (start + count).min(self.cols);
        if start >= end {
            return;
        }
        let removed = end - start;
        for col in start..end {
            self.cells[row][col] = Cell::default_blank();
        }
        let row_cells = &mut self.cells[row];
        for col in start..(self.cols - removed) {
            row_cells[col] = row_cells[col + removed];
        }
        for col in (self.cols - removed)..self.cols {
            row_cells[col] = Cell::default_blank();
        }
    }

    fn insert_chars(&mut self, count: usize) {
        let row = self.cursor_row;
        let start = self.cursor_col.min(self.cols);
        let count = count.min(self.cols - start);
        if count == 0 {
            return;
        }
        let row_cells = &mut self.cells[row];
        let mut col = self.cols;
        while col > start + count {
            col -= 1;
            row_cells[col] = row_cells[col - count];
        }
        for col in start..(start + count) {
            row_cells[col] = Cell::default_blank();
        }
    }

    fn erase_chars(&mut self, count: usize) {
        let row = self.cursor_row;
        let start = self.cursor_col.min(self.cols);
        let end = (start + count).min(self.cols);
        let blank = Cell::blank(self.style);
        for col in start..end {
            self.cells[row][col] = blank;
        }
    }
}

fn row_to_line(row: &[Cell]) -> AnsiLine {
    // Trim trailing default blank cells.
    let mut end = row.len();
    while end > 0 {
        let cell = &row[end - 1];
        if cell.ch == ' ' && cell.style == CellStyle::default() {
            end -= 1;
        } else {
            break;
        }
    }
    let mut spans: Vec<AnsiSpan> = Vec::new();
    for cell in &row[..end] {
        if cell.ch == '\0' {
            continue;
        }
        let style = &cell.style;
        let same = spans.last().map(|last| {
            last.fg == style.fg
                && last.bg == style.bg
                && last.bold == style.bold
                && last.dim == style.dim
                && last.italic == style.italic
                && last.underline == style.underline
                && last.inverse == style.inverse
        });
        if same == Some(true) {
            if let Some(last) = spans.last_mut() {
                last.text.push(cell.ch);
            }
        } else {
            spans.push(AnsiSpan {
                text: cell.ch.to_string(),
                fg: style.fg,
                bg: style.bg,
                bold: style.bold,
                dim: style.dim,
                italic: style.italic,
                underline: style.underline,
                inverse: style.inverse,
            });
        }
    }
    AnsiLine { spans }
}

fn char_width(ch: char) -> usize {
    let code = ch as u32;
    if code == 0 {
        return 0;
    }
    // Combining marks and zero-width characters.
    if matches!(
        code,
        0x0300..=0x036F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0xFE00..=0xFE0F
            | 0xFEFF
    ) {
        return 0;
    }
    if matches!(
        code,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Decode the next complete UTF-8 character from a streaming buffer.
fn next_utf8_char(pending: &mut Vec<u8>) -> Option<char> {
    if pending.is_empty() {
        return None;
    }
    let first = pending[0];
    if first < 0x80 {
        pending.remove(0);
        return Some(first as char);
    }
    let needed = if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else if first >> 3 == 0b11110 {
        4
    } else {
        pending.remove(0);
        return Some('\u{FFFD}');
    };
    if pending.len() < needed {
        // Wait for the rest unless an existing continuation byte is invalid.
        if pending[1..].iter().any(|b| b & 0xC0 != 0x80) {
            pending.remove(0);
            return Some('\u{FFFD}');
        }
        return None;
    }
    match std::str::from_utf8(&pending[..needed]) {
        Ok(text) => {
            let ch = text.chars().next().unwrap_or('\u{FFFD}');
            pending.drain(..needed);
            Some(ch)
        }
        Err(_) => {
            pending.remove(0);
            Some('\u{FFFD}')
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_text(screen: &TerminalScreen, row: usize) -> String {
        screen.lines()[row].plain()
    }

    #[test]
    fn sgr_colors_bold_and_reset() {
        let mut screen = TerminalScreen::new(40, 4);
        screen.feed_str("\x1b[1;31mERROR\x1b[0m ok \x1b[38;5;208m256\x1b[38;2;10;20;30mrgb\x1b[0m");
        let lines = screen.lines();
        assert_eq!(lines[0].plain(), "ERROR ok 256rgb");
        let spans = &lines[0].spans;
        assert_eq!(spans[0].text, "ERROR");
        assert!(spans[0].bold);
        assert_eq!(spans[0].fg, AnsiColor::Indexed(1));
        let span_256 = spans.iter().find(|s| s.text == "256").unwrap();
        assert_eq!(span_256.fg, AnsiColor::Indexed(208));
        let span_rgb = spans.iter().find(|s| s.text == "rgb").unwrap();
        assert_eq!(span_rgb.fg, AnsiColor::Rgb(10, 20, 30));
        assert_eq!(
            AnsiColor::Indexed(196).resolve_rgb(&[[0; 3]; 16]),
            (255, 0, 0)
        );
    }

    #[test]
    fn cursor_movement_and_line_erase() {
        let mut screen = TerminalScreen::new(20, 3);
        screen.feed_str("hello\x1b[2D\x1b[K");
        assert_eq!(row_text(&screen, 0), "hel");
        screen.feed_str("\x1b[1;1Hworld");
        assert_eq!(row_text(&screen, 0), "world");
        screen.feed_str("\x1b[2;3Habc\x1b[1K");
        assert_eq!(row_text(&screen, 1), "");
        screen.feed_str("\x1b[2J\x1b[Hclean");
        assert_eq!(row_text(&screen, 0), "clean");
        assert_eq!(row_text(&screen, 1), "");
    }

    #[test]
    fn carriage_return_overwrites_for_progress_bars() {
        let mut screen = TerminalScreen::new(20, 2);
        screen.feed_str("loading...\rdone");
        assert_eq!(row_text(&screen, 0), "doneing...");
        screen.feed_str("\r\x1b[2K\x1b[32m100%\x1b[0m");
        assert_eq!(row_text(&screen, 0), "100%");
    }

    #[test]
    fn newline_scrolls_and_fills_scrollback() {
        let mut screen = TerminalScreen::new(10, 2);
        screen.feed_str("line1\r\nline2\r\nline3");
        assert_eq!(row_text(&screen, 0), "line2");
        assert_eq!(row_text(&screen, 1), "line3");
        assert_eq!(screen.scrollback().len(), 1);
        assert_eq!(screen.scrollback()[0].plain(), "line1");
        assert_eq!(screen.all_lines().len(), 3);
    }

    #[test]
    fn insert_delete_chars_and_lines() {
        let mut screen = TerminalScreen::new(10, 3);
        screen.feed_str("abcdef\x1b[1;3H\x1b[2P");
        assert_eq!(row_text(&screen, 0), "abef");
        screen.feed_str("\x1b[2@XY");
        assert_eq!(row_text(&screen, 0), "abXYef");
        screen.feed_str("\x1b[2J\x1b[Hone\r\ntwo\r\nthree");
        // Screen holds 3 rows: scrollback has "one", visible two/three.
        screen.feed_str("\x1b[2;1H\x1b[L");
        assert_eq!(row_text(&screen, 0), "one");
        assert_eq!(row_text(&screen, 1), "");
        assert_eq!(row_text(&screen, 2), "two");
        screen.feed_str("\x1b[2;1H\x1b[M");
        assert_eq!(row_text(&screen, 0), "one");
        assert_eq!(row_text(&screen, 1), "two");
    }

    #[test]
    fn scroll_region_and_osc_title() {
        let mut screen = TerminalScreen::new(10, 4);
        screen.feed_str("a\r\nb\r\nc\r\nd");
        screen.feed_str("\x1b]0;cargo test\x07");
        assert_eq!(screen.title.as_deref(), Some("cargo test"));
        screen.feed_str("\x1b[2;3r");
        assert_eq!(screen.cursor(), (0, 0));
        screen.feed_str("\x1b[3;1Hx\ny");
        // Scroll region rows 2-3 (0-based 1..=2): "c" scrolled out of region,
        // top row "a" and bottom row "d" remain untouched.
        let rows: Vec<String> = (0..4).map(|r| row_text(&screen, r)).collect();
        assert_eq!(rows[0], "a");
        assert_eq!(rows[1], "x");
        assert!(rows[2].contains('y'), "{rows:?}");
        assert_eq!(rows[3], "d");
    }

    #[test]
    fn alternate_screen_saves_and_restores() {
        let mut screen = TerminalScreen::new(20, 3);
        screen.feed_str("main shell");
        screen.feed_str("\x1b[?1049h\x1b[Halternate");
        assert_eq!(row_text(&screen, 0), "alternate");
        screen.feed_str("\x1b[?1049l");
        assert_eq!(row_text(&screen, 0), "main shell");
    }

    #[test]
    fn handles_split_utf8_and_wide_characters() {
        let mut screen = TerminalScreen::new(24, 3);
        let bytes = "héllo 你好 → ✓".as_bytes();
        for chunk in bytes.chunks(2) {
            screen.feed(chunk);
        }
        assert_eq!(row_text(&screen, 0), "héllo 你好 → ✓");

        let mut narrow = TerminalScreen::new(3, 3);
        narrow.feed_str("你好");
        assert_eq!(row_text(&narrow, 0), "你");
        assert_eq!(row_text(&narrow, 1), "好");
    }

    #[test]
    fn tabs_backspace_and_mode_tracking() {
        let mut screen = TerminalScreen::new(24, 2);
        screen.feed_str("a\tb\x08c");
        assert_eq!(row_text(&screen, 0), format!("a{}c", " ".repeat(7)));
        assert!(screen.cursor_visible);
        screen.feed_str("\x1b[?25l\x1b[?2004h");
        assert!(!screen.cursor_visible);
        assert!(screen.bracketed_paste);
        screen.feed_str("\x1b[?2004l\x07");
        assert!(!screen.bracketed_paste);
        assert_eq!(screen.bell_count, 1);
    }

    #[test]
    fn resize_preserves_content_and_clamps_cursor() {
        let mut screen = TerminalScreen::new(10, 3);
        screen.feed_str("hello\r\nworld");
        screen.resize(6, 2);
        assert_eq!(row_text(&screen, 0), "hello");
        assert_eq!(row_text(&screen, 1), "world");
        assert!(screen.cursor().0 < 2 && screen.cursor().1 < 6);
        screen.resize(20, 5);
        assert_eq!(row_text(&screen, 0), "hello");
        assert_eq!(row_text(&screen, 4), "");
    }
}
