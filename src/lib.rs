//! Delimiter and header choices change this presentation only. The host
//! editor owns CSV serialization, history and writes.
use csv::ReaderBuilder;
use tenko_data_viewer::{event_key, json, option, Grid, Source, Table, Ui, Value, Viewer};

tenko_data_viewer::export_viewer!(Csv);

const DELIMITERS: [(&str, u8); 5] = [("Automatic", 0), ("Comma", b','), ("Tab", b'\t'), ("Semicolon", b';'), ("Pipe", b'|')];

#[derive(Default)]
struct Csv {
    source: Source,
    grid: Grid,
    source_mode: bool,
    delimiter: usize,
    detected: u8,
    no_header: bool,
    error: Option<String>,
}

impl Csv {
    fn decode(&mut self) {
        let text = self.source.text();
        let active = if self.delimiter == 0 { self.detected } else { DELIMITERS[self.delimiter].1 };
        self.error = match records(text, active, !self.no_header) {
            Ok(table) => { self.grid.load(table); None }
            Err(error) => { self.grid = Grid::default(); Some(error) }
        };
    }
}

impl Viewer for Csv {
    fn defaults(&mut self, settings: &Value) {
        let delimiter = match settings["delimiter"].as_str() {
            Some("comma") => 1, Some("tab") => 2, Some("semicolon") => 3, Some("pipe") => 4, _ => 0,
        };
        let no_header = settings["header"] == false;
        if self.delimiter == delimiter && self.no_header == no_header { return; }
        self.delimiter = delimiter;
        self.no_header = no_header;
        if !self.source.text().is_empty() { self.decode(); }
    }

    fn load(&mut self, _: &str, text: String) -> Result<(), String> {
        if !text.is_empty() && self.source.text() == text { return Ok(()); }
        if text.contains('\0') { return Err("Choose a UTF-8 delimited text file.".into()); }
        self.detected = delimiter(&text);
        self.source.load(text);
        self.decode();
        Ok(())
    }

    fn draw(&mut self, ui: &mut Ui) {
        ui.button("toolbar", "toggle", if self.source_mode { "Table" } else { "Source" }, false);
        if self.source_mode { return self.source.draw(ui); }
        let options = DELIMITERS.iter().enumerate().map(|(i, &(name,_))| {
            if i == 0 {
                let detected = DELIMITERS.iter().find(|(_, byte)| *byte == self.detected).map_or("Comma", |d| d.0);
                option("0", &format!("{name} · {detected}"))
            } else { option(&i.to_string(), name) }
        }).collect();
        ui.choices("toolbar", "delimiter", "Delimiter", &self.delimiter.to_string(), options);
        ui.check("toolbar", "header", "First row as headers", !self.no_header);
        if let Some(error) = &self.error {
            ui.caption("problem", error);
            ui.caption("tip", "Choose a different delimiter or inspect the source.");
        } else { self.grid.draw(ui); }
    }

    fn event(&mut self, event: &Value) -> bool {
        match event_key(event) {
            ("activate", "toggle") => self.source_mode = !self.source_mode,
            _ if self.source_mode => return self.source.event(event),
            ("change", "delimiter") => {
                let Some(i) = event["value"].as_str().and_then(|s| s.parse::<usize>().ok())
                    .filter(|&i| i < DELIMITERS.len()) else { return false };
                self.delimiter = i;
                self.decode();
            }
            ("change", "header") => { self.no_header = event["value"] == false; self.decode(); }
            _ => return self.error.is_none() && self.grid.event(event),
        }
        true
    }

    fn save(&self) -> Value {
        json!({"source":self.source.save(),"grid":self.grid.save(),"sourceMode":self.source_mode,
            "delimiter":self.delimiter,"noHeader":self.no_header})
    }

    fn restore(&mut self, state: &Value) {
        self.source.restore(&state["source"]);
        self.grid.restore(state.get("grid").unwrap_or(state));
        self.source_mode = state["sourceMode"] == true;
        self.no_header = state["noHeader"] == true;
        self.delimiter = state["delimiter"].as_u64().filter(|&i| i < DELIMITERS.len() as u64).unwrap_or(0) as usize;
    }
}

// Match the built-in viewer's delimiter preferences. Let the CSV parser handle
// escaped quotes and embedded line breaks even when sampling the first records.
fn delimiter(text: &str) -> u8 {
    let sample = &text.as_bytes()[..text.len().min(16 * 1024)];
    let mut best = (0, 0);
    let mut selected = b',';
    for candidate in [b',', b'\t', b';', b'|'] {
        let mut reader = ReaderBuilder::new()
            .delimiter(candidate)
            .has_headers(false)
            .flexible(true)
            .from_reader(sample);
        let mut widths = reader.byte_records().take(10).flatten().map(|r| r.len());
        let Some(width) = widths.next() else { continue };
        let score = (widths.filter(|&n| n == width).count() + 1, width);
        if width > 1 && score > best {
            selected = candidate;
            best = score;
        }
    }
    selected
}

fn records(text: &str, delimiter: u8, headers: bool) -> Result<Table, String> {
    let mut reader = ReaderBuilder::new().delimiter(delimiter)
        .has_headers(headers).flexible(true).from_reader(text.as_bytes());
    let mut columns = Vec::new();
    if headers {
        let header = reader.headers().map_err(|_| "Check the CSV header and encoding.")?;
        if header.len() > 64 { return Err("Choose a CSV with at most 64 columns.".into()); }
        if header.iter().any(|field| field.len() > 2048) {
            return Err("A CSV column title exceeds 2 KiB.".into());
        }
        columns = header.iter().map(|field| field.trim().to_owned()).collect();
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    for record in reader.records() {
        let number = rows.len() + if headers { 2 } else { 1 };
        let record = record.map_err(|e| format!("Check CSV record {number}. {e}"))?;
        let width = columns.len().max(record.len());
        if width > 64 || rows.len() >= 10_000 || (rows.len() + 1) * width > 50_000 {
            return Err("Table mode allows 64 columns, 10,000 rows and 50,000 cells.".into());
        }
        if record.iter().any(|field| field.len() > 2048) {
            return Err(format!("A field in CSV record {number} exceeds 2 KiB."));
        }
        columns.resize_with(width, String::new);
        rows.push(record.iter().map(str::to_owned).collect());
    }
    // Preserve fields beyond a short header. Keep empty or repeated
    // columns distinct by addressing them by index in the grid.
    for (index, column) in columns.iter_mut().enumerate() {
        if column.is_empty() { *column = format!("Column {}", index + 1); }
    }
    for row in &mut rows { row.resize_with(columns.len(), String::new); }
    Ok(Table { columns, rows })
}
