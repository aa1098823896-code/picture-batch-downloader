use regex_lite::Regex;
use serde::{Deserialize, Deserializer, de::{Error as _, MapAccess, Visitor}};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fmt, fs, io,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const TARGET: &str = "wasm32-unknown-unknown";
const LOCALES: &[(&str, &[&str])] = &[
    ("en", &["en"]), ("zh_TW", &["zh_TW"]), ("ja", &["ja"]), ("ko", &["ko"]), ("de", &["de"]),
    ("fr", &["fr"]), ("es", &["es", "es_419"]), ("pt", &["pt_BR", "pt_PT"]),
];
const NATIVE: &[(&str, &str)] = &[
    ("图片批量下载", "extensionName"),
    ("从当前页、整个窗口和侧边栏提取网页素材，分类、命名并下载。", "extensionDescription"),
    ("提取当前页面的图片", "extractPageImages"),
    ("放开鼠标下载", "dragPrompt"), ("拖到这里下载", "dragHeading"), ("关闭", "closeDragPanel"),
    ("已提交下载", "downloadSubmitted"), ("下载未启动，请重试", "downloadNotStarted"),
    ("操作没有完成", "pageOperationFailed"), ("编辑", "edit"), ("下载", "download"),
    ("另存为", "saveAs"), ("百度搜图", "baiduSearch"), ("提取图片", "extractImages"),
];
static SLOTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap());

struct Catalog(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Catalog {
    fn deserialize<D: Deserializer<'de>>(input: D) -> std::result::Result<Self, D::Error> {
        struct ReadCatalog;

        impl<'de> Visitor<'de> for ReadCatalog {
            type Value = Catalog;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of source strings and their distinct translations")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Catalog, M::Error> {
                let mut seen = BTreeSet::new();
                let mut entries = Vec::new();
                while let Some((source, value)) = map.next_entry::<String, String>()? {
                    if !seen.insert(source.clone()) {
                        return Err(M::Error::custom(format!("duplicate language key {source:?}")));
                    }
                    if value.trim().is_empty() || placeholders(&source) != placeholders(&value) {
                        return Err(M::Error::custom(format!("empty translation or different placeholders for {source:?}")));
                    }
                    entries.push((source, value));
                }
                Ok(Catalog(entries))
            }
        }
        input.deserialize_map(ReadCatalog)
    }
}

fn placeholders(text: &str) -> Vec<&str> {
    let mut found = SLOTS.captures_iter(text).filter_map(|item| item.get(1).map(|item| item.as_str())).collect::<Vec<_>>();
    found.sort_unstable();
    found
}

fn read_text(path: &Path) -> io::Result<String> {
    let mut text = fs::read_to_string(path)?;
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    Ok(text)
}

fn catalog(root: &Path, name: &str) -> Result<Catalog> {
    let path = root.join("locales").join(format!("{name}.json"));
    serde_json::from_str(&read_text(&path)?).map_err(|failure| format!("{}: {failure}", path.display()).into())
}

fn i18n(stage: &Path, root: &Path) -> Result<()> {
    let english = catalog(root, "en")?;
    let named = NATIVE.iter().copied().collect::<BTreeMap<_, _>>();
    let ids = english.0.iter().enumerate().map(|(index, (key, _))| {
        let id = named.get(key.as_str()).map_or_else(|| format!("m{index:03}"), |id| (*id).to_owned());
        (key.as_str(), id)
    }).collect::<BTreeMap<_, _>>();
    if let Some(missing) = named.keys().find(|key| !ids.contains_key(*key)) {
        return Err(format!("missing browser message {missing:?}").into());
    }
    fs::write(stage.join("locale-keys.js"), format!("export default {};\n", serde_json::to_string(&ids)?))?;
    let zh_cn = english.0.iter().map(|(key, _)| (key.clone(), key.clone())).collect();
    let mut translations = vec![(Catalog(zh_cn), &["zh_CN"][..])];
    for (language, variants) in LOCALES {
        translations.push((catalog(root, language)?, *variants));
    }
    for (language, names) in translations {
        if language.0.len() != ids.len() || language.0.iter().any(|(key, _)| !ids.contains_key(key.as_str())) {
            return Err(format!("incomplete or unknown language keys for {}", names.join(", ")).into());
        }
        let messages = language.0.iter().map(|(key, value)| (
            &ids[key.as_str()], json!({"message": value.replace('$', "$$")})
        )).collect::<BTreeMap<_, _>>();
        let messages = serde_json::to_string(&messages)? + "\n";
        for name in names {
            let directory = stage.join("_locales").join(name);
            fs::create_dir_all(&directory)?;
            fs::write(directory.join("messages.json"), &messages)?;
        }
    }
    Ok(())
}

fn copy_files(input: &Path, output: &Path, select: impl Fn(&Path) -> bool) -> io::Result<()> {
    for entry in fs::read_dir(input)? {
        let entry = entry?;
        let source = entry.path();
        if entry.file_type()?.is_file() && select(&source) {
            fs::copy(&source, output.join(entry.file_name()))?;
        }
    }
    Ok(())
}

struct Options {
    output: PathBuf,
    cargo: PathBuf,
    bindgen: PathBuf,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut args = env::args_os().skip(1);
        let mut output = None;
        let mut cargo = env::var_os("CARGO").map(PathBuf::from).unwrap_or_else(|| "cargo".into());
        let mut bindgen = PathBuf::from("wasm-bindgen");
        while let Some(arg) = args.next() {
            let destination = match arg.to_str() {
                Some("--output") => &mut output,
                Some("--cargo") => { cargo = args.next().ok_or("--cargo needs a path")?.into(); continue; }
                Some("--wasm-bindgen") => { bindgen = args.next().ok_or("--wasm-bindgen needs a path")?.into(); continue; }
                _ => return Err(format!("unknown option {}", arg.to_string_lossy()).into()),
            };
            *destination = Some(args.next().ok_or("--output needs a directory")?.into());
        }
        Ok(Self { output: output.ok_or("pass --output DIRECTORY")?, cargo, bindgen })
    }
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) { let _ = fs::remove_dir(&self.0); }
}

fn run(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    if !status.success() {
        return Err(format!("{} failed ({status})", command.get_program().to_string_lossy()).into());
    }
    Ok(())
}

fn wasm_path_config() -> Result<String> {
    let cargo_home = env::var_os("CARGO_HOME").map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".cargo")))
        .ok_or("Cargo home directory is unavailable")?;
    let cargo_home = env::current_dir()?.join(cargo_home);
    let mut flags = Vec::new();
    for (path, replacement) in [(Path::new(env!("CARGO_MANIFEST_DIR")), "/picture-batch-downloader"),
                                (cargo_home.as_path(), "/cargo")] {
        flags.push(format!("--remap-path-prefix={}={replacement}", path.display()));
        if let Ok(resolved) = path.canonicalize() && resolved != path {
            flags.push(format!("--remap-path-prefix={}={replacement}", resolved.display()));
        }
    }
    Ok(format!("target.{TARGET}.rustflags={}", serde_json::to_string(&flags)?))
}

fn bundle_runtime(bindgen: &Path, wasm: &Path, stage: &Path) -> Result<()> {
    let runtime = stage.join("runtime");
    run(Command::new(bindgen).arg(wasm).args(["--target", "web", "--out-name", "bindings", "--out-dir"])
        .arg(&runtime).args(["--no-typescript", "--remove-name-section", "--remove-producers-section"]))?;
    let mut fingerprint = DefaultHasher::new();
    for file in ["bindings.js", "bindings_bg.wasm"] {
        fs::read(runtime.join(file))?.hash(&mut fingerprint);
    }
    let published = format!("runtime-{:016x}", fingerprint.finish());
    fs::rename(&runtime, stage.join(&published))?;
    let bootstrap = stage.join("browser.js");
    let script = read_text(&bootstrap)?.replace("./runtime/bindings.js", &format!("./{published}/bindings.js"));
    fs::write(bootstrap, script)?;
    Ok(())
}

fn build(options: Options) -> Result<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize()?;
    let output = env::current_dir()?.join(&options.output);
    let leaf = output.file_name().ok_or("output must have a directory name")?;
    let parent = output.parent().ok_or("output has no parent")?;
    fs::create_dir_all(parent)?;
    let parent = parent.canonicalize()?;
    let output = parent.join(leaf);
    if output.starts_with(&root) || output.exists() {
        return Err("choose a new output directory outside the source tree".into());
    }
    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |path| root.join(path));
    run(Command::new(&options.cargo).args(["build", "--locked", "--release", "--lib", "--target", TARGET, "--target-dir"])
        .arg(&target).arg("--config").arg(wasm_path_config()?).current_dir(&root))?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temp = parent.join(format!(".picture-downloader-{}-{stamp}", std::process::id()));
    fs::create_dir(&temp)?;
    let temp = Temporary(temp.canonicalize()?);
    let stage = temp.0.join("package");
    fs::create_dir(&stage)?;
    let built = (|| -> Result<()> {
        copy_files(&root.join("extension"), &stage, |path| {
            path.file_name().is_some_and(|name| name == "manifest.json")
                || path.extension().and_then(|suffix| suffix.to_str()).is_some_and(|suffix| matches!(suffix, "html" | "js" | "css"))
        })?;
        copy_files(&root.join("icons"), &stage, |path| path.extension().is_some_and(|ext| ext == "png"))?;
        if !stage.join("icon-128.png").is_file() {
            return Err("the extension icon is missing".into());
        }
        let wasm = target.join(TARGET).join("release").join("picture_downloader.wasm");
        bundle_runtime(&options.bindgen, &wasm, &stage)?;
        let drag = stage.join("drag-download.js");
        let css = read_text(&root.join("src/drag.css"))?;
        fs::write(&drag, read_text(&drag)?.replace("/* drag stylesheet */ null", &serde_json::to_string(&css)?))?;
        i18n(&stage, &root)?;
        let manifest_file = stage.join("manifest.json");
        let mut manifest: Value = serde_json::from_str(&read_text(&manifest_file)?)?;
        manifest["name"] = json!("__MSG_extensionName__");
        manifest["description"] = json!("__MSG_extensionDescription__");
        manifest["default_locale"] = json!("en");
        manifest["action"]["default_title"] = json!("__MSG_extensionName__");
        fs::write(manifest_file, serde_json::to_string(&manifest)? + "\n")?;
        fs::rename(&stage, &output)?;
        Ok(())
    })();
    if built.is_err() && stage.canonicalize().is_ok_and(|path| path.parent() == Some(temp.0.as_path())) {
        let _ = fs::remove_dir_all(&stage);
    }
    built.map(|_| output)
}

fn main() -> Result<()> {
    println!("{}", build(Options::parse()?)?.display());
    Ok(())
}
