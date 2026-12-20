use super::*;

#[derive(Default)]
pub struct Minimap {
    area: Rect,
    total: usize,
    dots: Vec<u8>,
    shades: Vec<Color>,
}
impl Minimap {
    pub fn hit(&self, x: u16, y: u16) -> Option<usize> {
        if !self.area.contains((x, y).into()) {
            return None;
        }
        let dy = (y - self.area.y) as usize;
        Some((dy * 2 + 1) * self.total / (self.area.height as usize * 2))
    }
    pub(super) fn layout(&mut self, doc: &Document, area: Rect) {
        let total = doc.text().len_lines();
        let w = area.width as usize;
        let h = area.height as usize;
        let same =
            self.area.width == area.width && self.area.height == area.height && total == self.total;
        self.area = area;
        self.total = total;
        if w == 0 || (same && doc.reparse_from == usize::MAX) {
            return;
        }
        self.dots.resize(w * h, 0);
        self.shades.resize(h, FAINT);
        // Two horizontal samples and four source rows fit into one braille cell.
        const DOT: [[u8; 2]; 4] = [[1, 8], [2, 16], [4, 32], [64, 128]];
        for y in 0..h {
            if same && (y + 1) * total / h < doc.reparse_from {
                continue;
            }
            let cells = &mut self.dots[y * w..(y + 1) * w];
            cells.fill(0);
            let mut shade = FAINT;
            for (i, bits) in DOT.iter().enumerate() {
                let row = (y * 4 + i) * total / (h * 4);
                let mut col = 0;
                let mut first = true;
                for c in doc.text().line(row).chars() {
                    if col >= w * 4 {
                        break;
                    }
                    if !c.is_whitespace() {
                        if first {
                            shade = match c {
                                '/' | '#' => rgb(0x537965),
                                '{' | '}' | '[' | ']' => rgb(0x8c785a),
                                '\'' | '"' => rgb(0x987361),
                                _ if col == 0 => rgb(0x5388b0),
                                _ => FAINT,
                            };
                            first = false;
                        }
                        cells[col / 4] |= bits[(col / 2) % 2];
                    }
                    col += if c == '\t' { 4 - col % 4 } else { 1 };
                }
            }
            self.shades[y] = shade;
        }
    }
    pub(super) fn draw(&self, buf: &mut Buffer, doc: &Document, row: usize) {
        let w = self.area.width as usize;
        if w == 0 {
            return;
        }
        let h = self.area.height as usize;
        let from = doc.top * h / self.total;
        let end = ((doc.top + h) * h).div_ceil(self.total);
        for dy in 0..h {
            let y = self.area.y as usize + dy;
            let current = dy == row * h / self.total;
            let bg = if current {
                ACTIVE
            } else if (from..end).contains(&dy) {
                INPUT
            } else {
                PANEL
            };
            fill(buf, self.area.x as usize - 1, y, w + 1, bg);
            for (x, &dots) in self.dots[dy * w..(dy + 1) * w].iter().enumerate() {
                if dots == 0 {
                    continue;
                }
                let c = char::from_u32(0x2800 + dots as u32).unwrap();
                buf[(self.area.x + x as u16, y as u16)]
                    .set_char(c)
                    .set_fg(if current { ACCENT } else { self.shades[dy] });
            }
        }
    }
}
