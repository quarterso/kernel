//! Docker: the containers on this computer, and which of them belong to this project. Only read here; starting
//! and stopping runs `docker` in a terminal the person sees.

use std::path::Path;
use std::time::Duration;

use quarter_engine::process::ProcessRunner;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    pub image: String,
    pub running: bool,
    /// "Up 2 hours", as Docker says it.
    pub status: String,
    pub ports: String,
    pub ours: bool,
}

pub fn compose_file(root: &Path) -> Option<&'static str> {
    ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"].into_iter().find(|f| root.join(f).is_file())
}

pub fn list(root: &Path) -> Result<Vec<Container>, String> {
    let out = ProcessRunner::new("docker").with_timeout(Duration::from_secs(8)).run(&["ps", "-a", "--format", "{{json .}}"].map(String::from)).map_err(|e| e.to_string())?;
    if out.exit.code() != 0 {
        return Err(out.stderr.lines().next().unwrap_or("Docker is not running").to_string());
    }
    Ok(parse(&out.stdout, &root.to_string_lossy()))
}

fn parse(text: &str, root: &str) -> Vec<Container> {
    let mut v: Vec<Container> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| {
            let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            // "0.0.0.0:5432->5432/tcp, :::5432->5432/tcp" is one port to a person.
            let mut ports: Vec<String> = s("Ports").split(", ").filter_map(|p| p.split_once("->")).filter_map(|(a, _)| a.rsplit(':').next().map(String::from)).collect();
            ports.dedup();
            let ours = s("Labels").split(',').any(|l| l.strip_prefix("com.docker.compose.project.working_dir=").is_some_and(|d| d == root));
            Container { name: s("Names"), image: s("Image"), running: s("State") == "running", status: s("Status"), ports: ports.join(", "), ours }
        })
        .collect();
    v.sort_by(|a, b| (b.ours, b.running).cmp(&(a.ours, a.running)).then_with(|| a.name.cmp(&b.name)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_projects_containers_come_first() {
        let text = r#"{"Names":"other","Image":"redis:7","State":"running","Status":"Up 1 hour","Ports":"","Labels":""}
{"Names":"shop-db-1","Image":"postgres:17","State":"running","Status":"Up 2 hours","Ports":"0.0.0.0:5432->5432/tcp, :::5432->5432/tcp","Labels":"a=b,com.docker.compose.project.working_dir=/w/shop"}
broken"#;
        let c = parse(text, "/w/shop");
        assert_eq!(c.iter().map(|c| (c.name.as_str(), c.ours, c.ports.as_str())).collect::<Vec<_>>(), [("shop-db-1", true, "5432"), ("other", false, "")]);
    }
}
