use anyhow::Context;
use anyhow::bail;
use clap::Parser;
use mega::NodeIdStr;
use mega::Url;
use std::collections::HashMap;
use std::collections::HashSet;
use std::io::Write;

#[derive(Debug, Default, Copy, Clone)]
enum OutputFormat {
    #[default]
    Human,
    Json,
}

impl OutputFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Json => "json",
        }
    }
}

impl std::str::FromStr for OutputFormat {
    type Err = anyhow::Error;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input {
            "human" => Ok(Self::Human),
            "json" => Ok(Self::Json),
            _ => bail!("Unknown output format \"{input}\""),
        }
    }
}

impl std::fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Parser)]
#[command(about = "List a folder")]
pub struct Options {
    input: String,

    #[arg(short = 'r', long = "recursive", help = "Whether to list recursively")]
    recursive: bool,

    #[arg(long = "unsorted", help = "Whether to leave the output unsorted")]
    unsorted: bool,

    #[arg(
        long = "output-format",
        help = "Specify the output format",
        default_value_t = Default::default(),
    )]
    output_format: OutputFormat,
}

#[derive(Debug, serde::Serialize)]
struct Entry {
    id: NodeIdStr,
    name: String,
    kind: mega::FetchNodesNodeKind,
    parent_id: NodeIdStr,
    key: mega::FileOrFolderKey,
    public_url: Option<String>,
}

pub async fn exec(client: &mega::EasyClient, options: &Options) -> anyhow::Result<()> {
    let url = Url::parse(options.input.as_str()).context("Invalid url")?;

    let parsed_url = mega::ParsedMegaUrl::try_from(&url).context("Failed to parse folder url")?;
    let parsed_url = parsed_url
        .as_folder_url()
        .context("Url must be a folder url")?;
    let parent_id = match parsed_url.child_data.as_ref() {
        Some(child_data) if !child_data.is_file => Some(child_data.node_id.as_str()),
        Some(_child_data) => bail!("Cannot ls a file node"),
        None => None,
    };

    let response = client
        .fetch_nodes(
            Some(&parsed_url.folder_id),
            options.recursive || parent_id.is_some(),
        )
        .await
        .context("Failed to fetch")?;

    let mut children = HashSet::new();
    if options.recursive
        && let Some(parent_id) = parent_id
    {
        let mut stack = vec![parent_id];
        while let Some(node_id) = stack.pop() {
            for node in response.nodes.iter() {
                if !children.contains(node.parent_id.as_str()) {
                    continue;
                }
                if !node.kind.is_dir() {
                    continue;
                }

                stack.push(&node.id);
            }
            children.insert(node_id);
        }
    }

    let mut key_map = HashMap::new();
    key_map.insert(response.nodes[0].id.clone(), parsed_url.folder_key);
    let mut entries = Vec::with_capacity(response.nodes.len());
    for node in response.nodes.iter() {
        if let Some(parent_id) = parent_id
            && ((options.recursive && !children.contains(node.parent_id.as_str()))
                || (node.parent_id != parent_id))
        {
            continue;
        }

        let key = node.decrypt_key(&key_map)?;
        let decoded_attributes = node.decode_attributes(&key_map)?;

        if node.is_dir() {
            key_map.insert(node.id.clone(), parsed_url.folder_key);
        }

        let kind_str = match node.kind {
            mega::FetchNodesNodeKind::File => Some("file"),
            mega::FetchNodesNodeKind::Directory => Some("folder"),
            _ => None,
        };

        let public_url = kind_str.map(|kind_str| {
            format!(
                "https://mega.nz/folder/{}#{}/{}/{}",
                parsed_url.folder_id, parsed_url.folder_key, kind_str, node.id
            )
        });

        entries.push(Entry {
            id: node.id.clone(),
            name: decoded_attributes.name,
            kind: node.kind,
            parent_id: node.parent_id.clone(),
            key,
            public_url,
        });
    }
    if !options.unsorted {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
    }

    match options.output_format {
        OutputFormat::Human => {
            for entry in entries {
                println!("Id: {}", entry.id);
                println!("Name: {}", entry.name);
                println!("Type: {:?}", entry.kind);
                println!("Parent ID: {}", entry.parent_id);
                println!("Key: {}", entry.key);
                if let Some(public_url) = entry.public_url {
                    println!("Public Url: {public_url}",);
                }
                println!();
                println!();
            }
        }
        OutputFormat::Json => {
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            serde_json::to_writer(&mut lock, &entries)?;
            lock.flush()?;
        }
    }

    Ok(())
}
