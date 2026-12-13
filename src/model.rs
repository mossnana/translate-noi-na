use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const NAME: &str = "typhoon-translate1.5-4b-q4_k_m.gguf";
const SOURCE: &str = "https://huggingface.co/typhoon-ai/typhoon-translate1.5-4b-gguf/resolve/main/typhoon-translate1.5-4b-q4_k_m.gguf";
const SIZE: u64 = 2_497_276_032;
const CHECKSUM: &str = "11ab2464f4d2412e9018811dc93f8bfa12a17fc81bb40992e164b36f5d287177";
const BLOCK: usize = 1 << 20;

fn home() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("cannot find your data folder, use --model")?
        .join("translate-noi-na")
        .join(NAME))
}

fn from_ollama() -> Option<PathBuf> {
    let models = std::env::var_os("OLLAMA_MODELS")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".ollama").join("models")))?;
    Some(models.join("blobs").join(format!("sha256-{CHECKSUM}")))
}

fn whole(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|data| data.len() == SIZE)
}

pub fn locate(chosen: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = chosen {
        if !path.is_file() {
            bail!("cannot find the model {}", path.display());
        }
        return Ok(path.to_path_buf());
    }
    let home = home()?;
    if let Some(found) = [Some(home), from_ollama()]
        .into_iter()
        .flatten()
        .find(|path| whole(path))
    {
        return Ok(found);
    }
    bail!("the translation model is missing, run: translate-noi-na --fetch-model")
}

pub fn identity(path: &Path) -> String {
    let size = fs::metadata(path).map_or(0, |data| data.len());
    if size == SIZE {
        return CHECKSUM.to_string();
    }
    format!("{}:{size}", path.display())
}

fn checksum(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; BLOCK];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub fn fetch() -> Result<()> {
    if let Ok(path) = locate(None) {
        eprintln!("The model is ready: {}", path.display());
        return Ok(());
    }
    let path = home()?;
    let part = path.with_extension("gguf.part");
    fs::create_dir_all(path.parent().context("invalid data folder")?)?;
    let mut done = fs::metadata(&part).map_or(0, |data| data.len());
    if done < SIZE {
        let mut request = ureq::get(SOURCE);
        if done > 0 {
            request = request.header("Range", format!("bytes={done}-"));
        }
        let response = request.call().context("cannot download the model")?;
        let resumed = response.status().as_u16() == 206;
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&part)?;
        if !resumed {
            done = 0;
        }
        let mut body = response.into_body().into_reader();
        let mut buffer = vec![0; BLOCK];
        let mut shown = u64::MAX;
        loop {
            let count = body
                .read(&mut buffer)
                .context("the download stopped, run the command again to continue")?;
            if count == 0 {
                break;
            }
            file.write_all(&buffer[..count])?;
            done += count as u64;
            let percent = done * 100 / SIZE;
            if percent != shown {
                eprint!("\rDownloading the model, 2.5 GB: {percent}%");
                shown = percent;
            }
        }
        eprintln!();
    }
    if !whole(&part) {
        bail!("the download is incomplete, run the command again to continue");
    }
    eprintln!("Checking the download");
    if checksum(&part)? != CHECKSUM {
        fs::remove_file(&part)?;
        bail!("the downloaded model is damaged, run the command again");
    }
    fs::rename(&part, &path)?;
    eprintln!("The model is ready: {}", path.display());
    Ok(())
}
