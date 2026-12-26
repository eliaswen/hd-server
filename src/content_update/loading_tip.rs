use anyhow::{Context, Result, ensure};
use csv::{Reader, StringRecord};

pub(super) const LEVELS: &str = "data/exp_levels.csv";
pub(super) const TEXTS: &str = "localization/texts.csv";
const TIP_ID: &str = "TID_HINT_HD_SERVER_VERSION";
const TIP_TEXT: &str = concat!("Running on hd-server ", env!("CARGO_PKG_VERSION"), "!");

fn column(headers: &StringRecord, name: &str) -> Result<usize> {
    headers.iter().position(|field| field == name)
        .with_context(|| format!("missing {name} column"))
}

fn line_ending(bytes: &[u8]) -> &'static [u8] {
    match bytes.iter().position(|&byte| byte == b'\n') {
        Some(i) if i > 0 && bytes[i - 1] == b'\r' => b"\r\n",
        _ => b"\n",
    }
}

// The CSV parser can stop between CR and LF after reading a record.
fn record_boundary(bytes: &[u8], offset: u64) -> usize {
    let offset = offset as usize;
    if offset > 0 && bytes[offset - 1] == b'\r' && bytes.get(offset) == Some(&b'\n') {
        offset + 1
    } else {
        offset
    }
}

fn append_row(output: &mut Vec<u8>, row: &[u8], newline: &[u8]) {
    if !output.ends_with(b"\n") {
        output.extend_from_slice(newline);
    }
    output.extend_from_slice(row);
    output.extend_from_slice(newline);
}

pub(super) fn add_to_levels(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut csv = Reader::from_reader(bytes);
    let headers = csv.headers()?;
    let level = column(headers, "Level")?;
    let hint = column(headers, "LoadingHintTIDs")?;
    let mut cells = vec![""; headers.len()];
    cells[hint] = TIP_ID;
    let row = cells.join(",");
    let newline = line_ending(bytes);

    let mut records = csv.records();
    records.next().context("missing level types")??;
    let mut output = Vec::with_capacity(bytes.len());
    let mut copied = 0;
    let mut in_level = false;
    let mut has_tip = false;
    for record in records {
        let record = record?;
        if !record[level].is_empty() {
            if in_level && !has_tip {
                let start = record_boundary(bytes, record.position().unwrap().byte());
                output.extend_from_slice(&bytes[copied..start]);
                append_row(&mut output, row.as_bytes(), newline);
                copied = start;
            }
            record[level].parse::<u32>().context("invalid level")?;
            in_level = true;
            has_tip = false;
        }
        ensure!(in_level, "level continuation before first level");
        has_tip |= &record[hint] == TIP_ID;
    }
    ensure!(in_level, "missing level data");
    output.extend_from_slice(&bytes[copied..]);
    if !has_tip {
        append_row(&mut output, row.as_bytes(), newline);
    }
    Ok(output)
}

pub(super) fn add_text(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut csv = Reader::from_reader(bytes);
    let headers = csv.headers()?;
    let name = column(headers, "Name")?;
    let english = column(headers, "EN")?;
    let mut cells = vec![""; headers.len()];
    cells[name] = TIP_ID;
    cells[english] = TIP_TEXT;
    let mut record = StringRecord::new();
    ensure!(csv.read_record(&mut record)?, "missing localization types");
    let newline = line_ending(bytes);
    let mut found = None;
    while csv.read_record(&mut record)? {
        if &record[name] == TIP_ID {
            ensure!(found.is_none(), "duplicate {TIP_ID} localization");
            let start = record_boundary(bytes, record.position().unwrap().byte());
            let end = record_boundary(bytes, csv.position().byte());
            if &record[english] == TIP_TEXT {
                found = Some((start, end, None));
            } else {
                let updated: StringRecord = record.iter().enumerate()
                    .map(|(index, value)| if index == english { TIP_TEXT } else { value })
                    .collect();
                found = Some((start, end, Some(updated)));
            }
        }
    }

    let mut output = Vec::with_capacity(bytes.len());
    match found {
        Some((_, _, None)) => return Ok(bytes.to_vec()),
        Some((start, end, Some(updated))) => {
            output.extend_from_slice(&bytes[..start]);
            let terminator = if newline == b"\r\n" {
                csv::Terminator::CRLF
            } else {
                csv::Terminator::Any(b'\n')
            };
            let mut writer = csv::WriterBuilder::new().terminator(terminator).from_writer(&mut output);
            writer.write_record(&updated)?;
            writer.flush()?;
            drop(writer);
            output.extend_from_slice(&bytes[end..]);
        }
        None => {
            output.extend_from_slice(bytes);
            append_row(&mut output, cells.join(",").as_bytes(), newline);
        }
    }
    Ok(output)
}
