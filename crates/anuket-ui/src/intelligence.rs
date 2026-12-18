//! Lightweight workspace scanner powering the Project Intelligence surface.
//!
//! Pure `std`: walks the project root (skipping build/VCS directories), counts
//! files/functions/LOC, derives a file dependency graph, groups it into crate
//! clusters for the canvas visualization, and extracts per-file function
//! metrics for the inspector. The output is deterministic so the same project
//! always renders the same graph.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;

use crate::{
    ClusterHull, ExplorerEntry, FunctionInfo, GraphEdge, GraphNode, LanguageStat, ProjectScan,
};

const MAX_ENTRIES: usize = 520;
const MAX_FILE_BYTES: u64 = 600_000;
const MAX_NODES: usize = 16;

struct ScannedFile {
    relative: String,
    name: String,
    stem: String,
    language: &'static str,
    code: bool,
    loc: usize,
    text: String,
}

/// Scan `root` and produce the Project Intelligence model.
pub fn scan_project(root: &Path) -> ProjectScan {
    let mut entries: Vec<ExplorerEntry> = Vec::new();
    let mut files: Vec<ScannedFile> = Vec::new();
    let mut budget = MAX_ENTRIES;
    walk(root, root, 0, &mut entries, &mut files, &mut budget);

    let total_files = files.len();
    let total_loc: usize = files.iter().map(|f| f.loc).sum();
    let functions: usize = files.iter().map(|f| count_functions(&f.text)).sum();

    let languages = language_breakdown(&files);
    let unused = count_unused(&files);
    let (nodes, edges, clusters, core_node) = build_graph(&files);

    let affected = nodes
        .get(core_node)
        .map(|node| node.affected_nodes.len())
        .unwrap_or(0);
    let health_score = health_score(total_files, unused);

    let selected_file = nodes.get(core_node).map(|n| n.file.clone());
    let selected_functions = selected_file
        .as_ref()
        .and_then(|file| files.iter().find(|f| &f.relative == file))
        .map(|f| extract_functions(&f.text, 10))
        .unwrap_or_default();

    let mut explorer = entries;
    explorer.sort_by(|a, b| a.relative.cmp(&b.relative));
    for entry in &mut explorer {
        entry.depth = entry.relative.matches('/').count();
    }

    ProjectScan {
        root: root.display().to_string(),
        health_score,
        total_files,
        total_loc,
        functions,
        links: edges.len(),
        unused,
        affected,
        languages,
        explorer,
        nodes,
        edges,
        clusters,
        selected_file,
        selected_functions,
    }
}

fn skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "target"
            | "node_modules"
            | ".idea"
            | "dist"
            | "build"
            | ".qoder"
            | "out"
            | ".next"
            | "vendor"
    )
}

fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    entries: &mut Vec<ExplorerEntry>,
    files: &mut Vec<ScannedFile>,
    budget: &mut usize,
) {
    if depth > 7 || *budget == 0 {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = read_dir.filter_map(|entry| entry.ok()).collect();
    items.sort_by_key(|entry| {
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        (!is_dir, entry.file_name().to_string_lossy().to_lowercase())
    });

    for item in items {
        if *budget == 0 {
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let Ok(ft) = item.file_type() else {
            continue;
        };
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");

        if ft.is_dir() {
            if skip_dir(&name) {
                continue;
            }
            entries.push(ExplorerEntry {
                name,
                relative: relative.clone(),
                depth,
                is_dir: true,
            });
            *budget -= 1;
            walk(root, &path, depth + 1, entries, files, budget);
        } else if ft.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let Some(language) = language_for_ext(&ext) else {
                continue;
            };
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            if metadata.len() > MAX_FILE_BYTES {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let loc = text.lines().count();
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            entries.push(ExplorerEntry {
                name: name.clone(),
                relative: relative.clone(),
                depth,
                is_dir: false,
            });
            *budget -= 1;
            files.push(ScannedFile {
                relative,
                name,
                stem,
                language,
                code: is_code_language(language),
                loc,
                text,
            });
        }
    }
}

fn language_for_ext(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "rs" => "Rust",
        "ts" | "tsx" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "py" => "Python",
        "go" => "Go",
        "toml" => "TOML",
        "md" | "markdown" => "Markdown",
        "json" | "jsonc" => "JSON",
        "css" | "scss" | "less" => "CSS",
        "html" | "htm" => "HTML",
        "sh" | "bash" | "zsh" | "ps1" => "Shell",
        "yml" | "yaml" => "YAML",
        "sql" => "SQL",
        "swift" => "Swift",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "c" | "h" => "C",
        "cpp" | "cc" | "cxx" | "hpp" => "C++",
        "txt" | "lock" | "cfg" | "ini" => "Text",
        _ => return None,
    })
}

fn is_code_language(language: &str) -> bool {
    matches!(
        language,
        "Rust"
            | "TypeScript"
            | "JavaScript"
            | "Python"
            | "Go"
            | "Swift"
            | "Java"
            | "Kotlin"
            | "C"
            | "C++"
            | "CSS"
            | "HTML"
            | "SQL"
    )
}

fn language_breakdown(files: &[ScannedFile]) -> Vec<LanguageStat> {
    let mut map: HashMap<&'static str, (usize, usize)> = HashMap::new();
    for file in files {
        let entry = map.entry(file.language).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += file.loc.max(1);
    }
    let total: usize = map.values().map(|(_, loc)| *loc).sum::<usize>().max(1);
    let mut stats: Vec<LanguageStat> = map
        .into_iter()
        .map(|(name, (files, loc))| LanguageStat {
            name: name.to_string(),
            files,
            percent: (loc as f32 / total as f32) * 100.0,
        })
        .collect();
    stats.sort_by(|a, b| b.percent.partial_cmp(&a.percent).unwrap_or(std::cmp::Ordering::Equal));
    stats.truncate(8);
    stats
}

fn fn_decl_name(line: &str) -> Option<String> {
    let mut s = line.trim_start();
    for _ in 0..5 {
        let mut changed = false;
        for prefix in [
            "pub(crate) ",
            "pub(super) ",
            "pub ",
            "export ",
            "default ",
            "async ",
            "unsafe ",
            "const ",
            "static ",
        ] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start();
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let rest = s
        .strip_prefix("fn ")
        .or_else(|| s.strip_prefix("def "))
        .or_else(|| s.strip_prefix("function "))
        .or_else(|| s.strip_prefix("func "))?;
    let rest = rest.trim_start();
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    if name.is_empty() || name == "async" {
        None
    } else {
        Some(name)
    }
}

fn count_functions(text: &str) -> usize {
    text.lines().filter(|line| fn_decl_name(line).is_some()).count()
}

fn extract_functions(text: &str, limit: usize) -> Vec<FunctionInfo> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let Some(name) = fn_decl_name(line) else {
            continue;
        };
        let end = (idx + 26).min(lines.len());
        let body = &lines[idx..end];
        let complexity = 1 + body
            .iter()
            .filter(|l| {
                let t = l.trim_start();
                t.starts_with("if ")
                    || t.starts_with("if(")
                    || t.starts_with("match ")
                    || t.starts_with("for ")
                    || t.starts_with("while ")
                    || t.starts_with("loop")
                    || t.contains("&&")
                    || t.contains("||")
            })
            .count() as u32;
        out.push(FunctionInfo {
            name,
            line: idx + 1,
            complexity,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn file_is_unused(file: &ScannedFile, code_files: &[&ScannedFile]) -> bool {
    if !file.code {
        return false;
    }
    if matches!(file.stem.as_str(), "lib" | "main" | "mod" | "index" | "layout") {
        return false;
    }
    !code_files.iter().any(|other| {
        other.relative != file.relative && other.text.contains(&file.stem)
    })
}

fn count_unused(files: &[ScannedFile]) -> usize {
    let code_files: Vec<&ScannedFile> = files.iter().filter(|f| f.code).collect();
    code_files
        .iter()
        .filter(|file| file_is_unused(file, &code_files))
        .count()
}

fn health_score(total_files: usize, unused: usize) -> u8 {
    let mut score: i32 = 88;
    score -= (unused as i32) * 4;
    if total_files > 80 {
        score -= 8;
    } else if total_files > 40 {
        score -= 4;
    }
    score.clamp(38, 95) as u8
}

fn cluster_for(relative: &str) -> String {
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.first() == Some(&"crates") && parts.len() > 2 {
        parts[1].to_string()
    } else if parts.len() > 1 {
        parts[0].to_string()
    } else {
        "root".to_string()
    }
}

fn build_graph(files: &[ScannedFile]) -> (Vec<GraphNode>, Vec<GraphEdge>, Vec<ClusterHull>, usize) {
    let mut candidates: Vec<&ScannedFile> = files.iter().filter(|f| f.code).collect();
    // Prefer cohesive source modules over giant generated files.
    candidates.sort_by(|a, b| b.loc.cmp(&a.loc));
    // Spread selection across clusters so the graph is not one giant crate.
    let mut by_cluster: BTreeMap<String, Vec<&ScannedFile>> = BTreeMap::new();
    for file in &candidates {
        by_cluster
            .entry(cluster_for(&file.relative))
            .or_default()
            .push(*file);
    }
    let mut selected: Vec<&ScannedFile> = Vec::new();
    let mut round = 0;
    loop {
        let mut added = false;
        for group in by_cluster.values() {
            if let Some(file) = group.get(round) {
                selected.push(*file);
                added = true;
                if selected.len() >= MAX_NODES {
                    break;
                }
            }
        }
        if !added || selected.len() >= MAX_NODES {
            break;
        }
        round += 1;
    }
    if selected.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new(), 0);
    }
    selected.sort_by(|a, b| b.loc.cmp(&a.loc));

    // Cluster list preserving first-seen order of the selected files.
    let mut cluster_names: Vec<String> = Vec::new();
    for file in &selected {
        let cluster = cluster_for(&file.relative);
        if !cluster_names.contains(&cluster) {
            cluster_names.push(cluster);
        }
    }
    let cluster_count = cluster_names.len().max(1);

    // Cluster anchor positions around an ellipse (upper-left heavy like mockup).
    let anchors: Vec<(f32, f32)> = (0..cluster_count)
        .map(|k| {
            if cluster_count == 1 {
                (0.5, 0.52)
            } else {
                let angle = -std::f32::consts::FRAC_PI_2
                    + (k as f32) * std::f32::consts::TAU / cluster_count as f32;
                (
                    (0.5 + angle.cos() * 0.27).clamp(0.12, 0.88),
                    (0.52 + angle.sin() * 0.24).clamp(0.12, 0.88),
                )
            }
        })
        .collect();

    let mut nodes: Vec<GraphNode> = Vec::new();
    let mut per_cluster: HashMap<usize, usize> = HashMap::new();
    let core_index = 0usize; // largest file is the core node
    for (i, file) in selected.iter().enumerate() {
        let cluster_name = cluster_for(&file.relative);
        let cluster = cluster_names.iter().position(|c| c == &cluster_name).unwrap_or(0);
        let slot = *per_cluster.entry(cluster).or_insert(0);
        per_cluster.insert(cluster, slot + 1);
        let (ax, ay) = anchors[cluster];
        let x;
        let y;
        if i == core_index {
            x = 0.44;
            y = 0.62;
        } else if slot == 0 {
            x = ax;
            y = ay;
        } else {
            let angle = (slot as f32) * 2.399_963 + cluster as f32 * 0.7;
            let radius = 0.055 + 0.022 * slot as f32;
            x = (ax + angle.cos() * radius).clamp(0.08, 0.92);
            y = (ay + angle.sin() * radius * 0.8).clamp(0.08, 0.92);
        }
        let base = ((file.loc as f32) / 38.0).sqrt().clamp(10.0, 25.0);
        let radius = if i == core_index { 31.0 } else { base };
        let label = truncate_label(&file.name, 13);
        nodes.push(GraphNode {
            id: i,
            label,
            file: file.relative.clone(),
            x,
            y,
            radius,
            cluster,
            core: i == core_index,
            loc: file.loc,
            language: file.language.to_string(),
            incoming: 0,
            outgoing: 0,
            affected_nodes: Vec::new(),
            blast_depth: 0,
            unused: false,
        });
    }

    // Dependency edges from source references (file stems + crate identifiers).
    let generic_stems: HashSet<&str> = ["lib", "main", "mod", "index", "layout", "shell", "theme"]
        .into_iter()
        .collect();
    let mut edge_set: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut out_degree: Vec<usize> = vec![0; nodes.len()];
    for i in 0..nodes.len() {
        let Some(src) = files.iter().find(|f| f.relative == nodes[i].file) else {
            continue;
        };
        for j in 0..nodes.len() {
            if i == j || out_degree[i] >= 5 {
                continue;
            }
            let dst = &nodes[j];
            let Some(dst_file) = files.iter().find(|f| f.relative == dst.file) else {
                continue;
            };
            let stem_hit = !generic_stems.contains(dst_file.stem.as_str())
                && src.text.contains(&dst_file.stem);
            let crate_hit = nodes[i].cluster != nodes[j].cluster && {
                let crate_ident = cluster_names[nodes[j].cluster].replace('-', "_");
                src.text.contains(&crate_ident)
            };
            if stem_hit || crate_hit {
                if edge_set.insert((i, j)) {
                    out_degree[i] += 1;
                }
            }
        }
    }
    // Core node fans out to every otherwise-unconnected node so the graph reads
    // as one connected system.
    for j in 0..nodes.len() {
        if j == core_index {
            continue;
        }
        let connected = edge_set.iter().any(|&(from, to)| from == j || to == j);
        if !connected {
            edge_set.insert((core_index, j));
        }
    }
    if edge_set.is_empty() && nodes.len() > 1 {
        for j in 1..nodes.len().min(7) {
            edge_set.insert((core_index, j));
        }
    }
    let edges: Vec<GraphEdge> = edge_set
        .into_iter()
        .map(|(from, to)| GraphEdge { from, to })
        .collect();

    // Per-node signals: direct connections and transitive impact in the
    // undirected dependency graph (BFS shortest-path depth from each node).
    let code_files: Vec<&ScannedFile> = files.iter().filter(|f| f.code).collect();
    let mut incoming = vec![0usize; nodes.len()];
    let mut outgoing = vec![0usize; nodes.len()];
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for edge in &edges {
        if edge.from < nodes.len() && edge.to < nodes.len() {
            outgoing[edge.from] += 1;
            incoming[edge.to] += 1;
            if !adjacency[edge.from].contains(&edge.to) {
                adjacency[edge.from].push(edge.to);
                adjacency[edge.to].push(edge.from);
            }
        }
    }
    let node_count = nodes.len();
    for node in nodes.iter_mut() {
        let Some(file) = files.iter().find(|f| f.relative == node.file) else {
            continue;
        };
        node.incoming = incoming[node.id];
        node.outgoing = outgoing[node.id];
        node.unused = file_is_unused(file, &code_files);
        let mut distances = vec![usize::MAX; node_count];
        let mut queue: VecDeque<usize> = VecDeque::new();
        distances[node.id] = 0;
        queue.push_back(node.id);
        while let Some(current) = queue.pop_front() {
            for &next in &adjacency[current] {
                if distances[next] == usize::MAX {
                    distances[next] = distances[current] + 1;
                    queue.push_back(next);
                }
            }
        }
        let mut affected = Vec::new();
        let mut depth = 0usize;
        for (index, distance) in distances.iter().enumerate() {
            if index != node.id && *distance != usize::MAX {
                affected.push(index);
                depth = depth.max(*distance);
            }
        }
        node.affected_nodes = affected;
        node.blast_depth = depth;
    }

    // Cluster hulls: bounding boxes around member nodes (+ label strip).
    let mut clusters: Vec<ClusterHull> = Vec::new();
    for (cluster_idx, name) in cluster_names.iter().enumerate() {
        let members: Vec<&GraphNode> = nodes.iter().filter(|n| n.cluster == cluster_idx).collect();
        if members.is_empty() {
            continue;
        }
        let min_x = members.iter().map(|n| n.x).fold(f32::MAX, f32::min);
        let max_x = members.iter().map(|n| n.x).fold(f32::MIN, f32::max);
        let min_y = members.iter().map(|n| n.y).fold(f32::MAX, f32::min);
        let max_y = members.iter().map(|n| n.y).fold(f32::MIN, f32::max);
        let pad_x = 0.07;
        let pad_y = 0.075;
        let x = (min_x - pad_x).clamp(0.02, 0.96);
        let y = (min_y - pad_y - 0.02).clamp(0.02, 0.96);
        let w = ((max_x - min_x) + pad_x * 2.0).clamp(0.1, 0.92);
        let h = ((max_y - min_y) + pad_y * 2.0 + 0.02).clamp(0.1, 0.92);
        clusters.push(ClusterHull {
            label: truncate_label(name, 26),
            cluster: cluster_idx,
            x,
            y,
            w,
            h,
        });
    }

    (nodes, edges, clusters, core_index)
}

fn truncate_label(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        let mut out: String = value.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Summarise function hotspots for an arbitrary file (used by the shell when
/// the inspector selection changes).
pub fn functions_for_file(root: &Path, relative: &str) -> Vec<FunctionInfo> {
    let path = root.join(relative);
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    extract_functions(&text, 12)
}
