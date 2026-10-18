use std::fs::{self, File};
use std::io::{BufWriter, Write};

enum Writer {
    Plain(BufWriter<File>),
    Zstd(zstd::Encoder<'static, BufWriter<File>>),
}

/// Arquivos de saída com cota: um arquivo por grupo, escrito até ter `size` itens.
pub struct Buckets {
    pub files: Vec<String>,
    writers: Vec<Writer>,
    pub counts: Vec<u32>,
    /// Itens por grupo. 0 = sem limite.
    pub size: u32,
}

impl Buckets {
    /// Cria `base_out/<nome>.<ext>` para cada nome, substituindo os arquivos de uma execução anterior.
    /// Arquivos terminados em `.zst` saem comprimidos.
    pub fn new(base_out: &str, names: Vec<String>, ext: &str, size: u32) -> std::io::Result<Self> {
        clear_output_dir(base_out)?;
        let mut files = Vec::new();
        let mut writers = Vec::new();
        for name in names {
            let file = format!("{}/{}.{}", base_out, name, ext);
            let out = BufWriter::new(File::create(&file)?);
            writers.push(if ext.ends_with(".zst") {
                Writer::Zstd(zstd::Encoder::new(out, 3)?)
            } else {
                Writer::Plain(out)
            });
            files.push(file);
        }
        let counts = vec![0; files.len()];
        Ok(Self {
            files,
            writers,
            counts,
            size,
        })
    }

    pub fn has_room(&self, i: usize) -> bool {
        self.size == 0 || self.counts[i] < self.size
    }

    pub fn full(&self) -> usize {
        (0..self.counts.len())
            .filter(|&i| !self.has_room(i))
            .count()
    }

    pub fn all_full(&self) -> bool {
        self.size > 0 && self.full() == self.counts.len()
    }

    pub fn total(&self) -> u64 {
        self.counts.iter().map(|&c| c as u64).sum()
    }

    pub fn write(&mut self, i: usize, bytes: &[u8]) {
        let _ = match &mut self.writers[i] {
            Writer::Plain(w) => w.write_all(bytes),
            Writer::Zstd(w) => w.write_all(bytes),
        };
        self.counts[i] += 1;
    }

    pub fn finish(self) -> std::io::Result<()> {
        for w in self.writers {
            match w {
                Writer::Plain(mut w) => w.flush()?,
                Writer::Zstd(w) => w.finish()?.flush()?,
            }
        }
        Ok(())
    }

    /// "  <arquivo>  <contagem>" por grupo e o total, para o resumo.
    pub fn table(&self, total_label: &str) -> String {
        let width = self
            .files
            .iter()
            .map(|f| f.len())
            .max()
            .unwrap_or(0)
            .max(42);
        let mut s = String::new();
        for (file, count) in self.files.iter().zip(&self.counts) {
            s.push_str(&format!("  {:<width$} {:>12}\n", file, count));
        }
        s.push_str(&format!("  {:<width$} {:>12}\n", total_label, self.total()));
        s
    }
}

/// Cria a pasta de saída e apaga as saídas e o resumo de uma execução anterior com o mesmo nome para uma amostra nunca misturar duas execuções.
fn clear_output_dir(base_out: &str) -> std::io::Result<()> {
    fs::create_dir_all(base_out)?;
    for entry in fs::read_dir(base_out)?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".pgn") || name.ends_with(".jsonl.zst") || name == "summary.txt" {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
