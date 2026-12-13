use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use segel_core::{Capabilities, Span, Stream};
use segel_frontend::{
    Diagnostic, MAX_PROJECT_BYTES, MAX_PROJECT_MODULES, MAX_SOURCE_BYTES, Module, ProjectSource,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    root: String,
    modules: Vec<Declaration>,
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    capabilities: Capabilities,
    #[serde(default)]
    heap_budget: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    name: String,
    path: PathBuf,
}

#[derive(Clone)]
pub(crate) struct Project {
    root: String,
    sources: Vec<Source>,
    streams: Vec<Stream>,
    capabilities: Capabilities,
    heap_budget: Option<u64>,
}

#[derive(Clone)]
struct Source {
    module: String,
    path: PathBuf,
    text: Arc<str>,
}

pub(crate) fn is_manifest(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "sgproject")
}

impl Project {
    pub(crate) fn snapshot(&self) -> Value {
        let modules: Vec<_> = self
            .sources
            .iter()
            .map(|source| json!({"name": source.module, "source": &*source.text}))
            .collect();
        let mut snapshot = json!({"root": self.root, "streams": self.streams, "modules": modules});
        if let Some(heap_budget) = self.heap_budget {
            snapshot["heap_budget"] = json!(heap_budget);
        }
        if !self.capabilities.is_empty() {
            snapshot["capabilities"] = json!(self.capabilities);
        }
        snapshot
    }

    pub(crate) fn read(manifest_path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let source = read_limited(manifest_path, 65_536)?;
        let mut manifest: Manifest = serde_json::from_str(&source)?;
        if manifest.format != 1 {
            return Err("unsupported project manifest format".into());
        }
        manifest.capabilities.validate()?;
        if manifest.modules.is_empty() || manifest.modules.len() > MAX_PROJECT_MODULES {
            return Err("a project must declare between 1 and 256 modules".into());
        }
        let dir = manifest_path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = fs::canonicalize(dir)?;
        manifest
            .modules
            .sort_by(|left, right| left.name.cmp(&right.name));
        let mut files = HashSet::new();
        let mut sources = Vec::with_capacity(manifest.modules.len());
        let mut remaining = MAX_PROJECT_BYTES + 1;
        for module in manifest.modules {
            if module.path.extension().is_none_or(|ext| ext != "sg")
                || !module
                    .path
                    .components()
                    .all(|component| matches!(component, Component::Normal(_)))
            {
                return Err(format!("invalid module path `{}`", module.path.display()).into());
            }
            let path = fs::canonicalize(dir.join(&module.path)).map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", module.path.display()))
            })?;
            if !path.starts_with(&dir) || !files.insert(path.clone()) {
                return Err(format!(
                    "module file must be unique and inside the project: `{}`",
                    module.path.display()
                )
                .into());
            }
            if remaining == 0 {
                return Err("project exceeds its source byte limit".into());
            }
            let text = read_limited(&path, MAX_SOURCE_BYTES.min(remaining - 1))?;
            remaining -= text.len() + 1;
            sources.push(Source {
                module: module.name,
                path,
                text: text.into(),
            });
        }
        Ok(Self {
            root: manifest.root,
            sources,
            streams: manifest.streams,
            capabilities: manifest.capabilities,
            heap_budget: manifest.heap_budget,
        })
    }

    pub(crate) fn check(&self) -> Result<Module, Diagnostic> {
        let input: Vec<_> = self
            .sources
            .iter()
            .map(|source| ProjectSource {
                module: &source.module,
                source: &source.text,
            })
            .collect();
        segel_frontend::check_project_with_capabilities(
            &input,
            &self.root,
            &self.streams,
            &self.capabilities,
        )
        .map(|module| module.with_heap_budget(self.heap_budget))
    }

    pub(crate) fn location(&self, span: Span) -> (&Path, &str, Span) {
        let (source, span) = self.source_location(span);
        (&source.path, &source.text, span)
    }

    pub(crate) fn module_location(&self, span: Span) -> (&str, &str, Span) {
        let (source, span) = self.source_location(span);
        (&source.module, &source.text, span)
    }

    fn source_location(&self, span: Span) -> (&Source, Span) {
        let mut base = 0;
        for source in &self.sources {
            let end = base + source.text.len() as u32;
            if span.start <= end {
                return (
                    source,
                    Span {
                        start: span.start - base,
                        end: span.end.min(end) - base,
                    },
                );
            }
            base = end + 1;
        }
        (&self.sources[0], Span::default())
    }

    pub(crate) fn module_offset(&self, name: &str) -> Option<u32> {
        let mut offset = 0;
        for source in &self.sources {
            if source.module == name {
                return Some(offset);
            }
            offset += source.text.len() as u32 + 1;
        }
        None
    }

    pub(crate) fn module_text_mut(&mut self, name: &str) -> Option<&mut Arc<str>> {
        let index = self
            .sources
            .binary_search_by(|source| source.module.as_str().cmp(name))
            .ok()?;
        Some(&mut self.sources[index].text)
    }

    pub(crate) fn within_source_limit(&self) -> bool {
        self.sources
            .iter()
            .map(|source| source.text.len())
            .sum::<usize>()
            + self.sources.len().saturating_sub(1)
            <= MAX_PROJECT_BYTES
    }

    pub(crate) fn includes(&self, output: &Path) -> bool {
        fs::canonicalize(output)
            .is_ok_and(|output| self.sources.iter().any(|source| source.path == output))
    }
}

fn read_limited(path: &Path, limit: usize) -> io::Result<String> {
    let read = || -> io::Result<String> {
        if !fs::metadata(path)?.is_file() {
            return Err(io::Error::other("expected a regular file"));
        }
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(io::Error::other("input exceeds its byte limit"));
        }
        String::from_utf8(bytes).map_err(io::Error::other)
    };
    read().map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))
}
