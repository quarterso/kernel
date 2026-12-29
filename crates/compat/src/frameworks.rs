//! What other build tools and frameworks can do with a folder, known by the files they leave in it. Embedded ones
//! come first: where one is found, the plain CMake or Make tasks beneath it would be the wrong way in.

use std::path::Path;

use serde_json::Value;

use crate::shell::quote;
use crate::task::TaskGroup::{self, Build, Other, Run, Test};
use crate::task::{Task, TaskSource, guess};
use crate::{Os, io, jsonc};

/// What a folder holds, looked at once.
struct Here<'a> {
    root: &'a Path,
    os: Os,
    names: Vec<String>,
}

type Row = (&'static str, &'static str, TaskGroup);

impl Here<'_> {
    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    /// The first file with one of these endings.
    fn ending(&self, ends: &[&str]) -> Option<&str> {
        self.names.iter().find(|n| ends.iter().any(|e| n.len() > e.len() && n.to_lowercase().ends_with(e))).map(String::as_str)
    }

    fn text(&self, name: &str) -> String {
        if self.has(name) { io::read_text(&self.root.join(name)).ok().flatten().unwrap_or_default() } else { String::new() }
    }

    fn task(&self, tool: &'static str, name: &str, command: String, group: TaskGroup) -> Task {
        Task::new(TaskSource::Framework(tool), format!("{tool}: {name}"), command, self.root, group)
    }

    fn rows(&self, tool: &'static str, rows: &[Row]) -> Vec<Task> {
        rows.iter().map(|(n, c, g)| self.task(tool, n, c.to_string(), *g)).collect()
    }
}

/// The tasks, and whether one of them drives CMake itself, so that plain CMake is not offered beside it.
pub fn tasks(root: &Path, os: Os) -> (Vec<Task>, bool) {
    let names = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let mut h = Here { root, os, names };
    h.names.sort();
    let mut out = vec![];
    let cmake = h.text("CMakeLists.txt");
    let drives = embedded(&h, &cmake, &mut out);
    languages(&h, &mut out);
    web(&h, &mut out);
    around(&h, &mut out);
    (out, drives)
}

fn embedded(h: &Here, cmake: &str, out: &mut Vec<Task>) -> bool {
    let mut drives = false;
    if h.has("platformio.ini") {
        out.extend(h.rows("pio", &[("build", "pio run", Build), ("upload", "pio run --target upload", Run), ("test", "pio test", Test), ("serial monitor", "pio device monitor", Other), ("clean", "pio run --target clean", Other)]));
        let envs: Vec<String> = sections(&h.text("platformio.ini"), "env:");
        for e in envs.iter().filter(|_| envs.len() > 1) {
            out.push(h.task("pio", &format!("upload {e}"), format!("pio run --environment {} --target upload", quote(h.os, e)), Other));
        }
    }
    if cmake.contains("/tools/cmake/project.cmake") || cmake.contains("IDF_PATH") {
        drives = true;
        out.extend(h.rows("idf", &[("build", "idf.py build", Build), ("flash and monitor", "idf.py flash monitor", Run), ("menuconfig", "idf.py menuconfig", Other), ("size", "idf.py size", Other), ("clean", "idf.py fullclean", Other)]));
    }
    if cmake.contains("find_package(Zephyr") || h.has("west.yml") {
        drives = true;
        // The board is the person's: west remembers it in the build folder, or reads it from BOARD.
        out.extend(h.rows("west", &[("build", "west build", Build), ("flash", "west flash", Run), ("debug", "west debug", Other), ("menuconfig", "west build --target menuconfig", Other), ("test", "west twister -T .", Test)]));
    }
    if cmake.contains("pico_sdk_init") {
        out.push(h.task("pico", "load onto the board", "cmake -S . -B build && cmake --build build && picotool load --verify --execute build/*.uf2".into(), Run));
    }
    if h.ending(&[".ino"]).is_some() {
        let mut rows = h.rows("arduino", &[("compile", "arduino-cli compile", Build), ("upload", "arduino-cli upload", Run), ("serial monitor", "arduino-cli monitor", Other), ("boards", "arduino-cli board list", Other)]);
        if !h.text("sketch.yaml").contains("default_fqbn") {
            for t in &mut rows[..2] {
                *t = t.clone().warn("Needs a board once. Attach it and run: arduino-cli board attach -b NAME");
            }
        }
        out.extend(rows);
    }
    if h.has("Embed.toml") || h.has("memory.x") {
        out.extend(h.rows("embedded rust", &[("flash and run", "cargo embed --release", Run), ("size", "cargo size --release", Other)]));
    }
    if h.has("mbed_app.json") || h.has("mbed-os.lib") {
        out.extend(h.rows("mbed", &[("build", "mbed-tools compile", Build), ("configure", "mbed-tools configure", Other)]));
    }
    if h.ending(&[".cproj"]).is_some() && h.ending(&[".fpga"]).is_some() {
        out.extend(h.rows("fpga", &[("build", "make", Build)]));
    }
    if h.has("package.xml") && cmake.contains("ament_") || h.has("colcon.meta") || h.has("src") && h.root.join("src").read_dir().into_iter().flatten().flatten().any(|e| e.path().join("package.xml").is_file()) {
        drives |= cmake.contains("ament_");
        out.extend(h.rows("ros", &[("build", "colcon build --symlink-install", Build), ("test", "colcon test", Test), ("test results", "colcon test-result --verbose", Other)]));
    }
    if h.ending(&[".core"]).is_some() && h.has("fusesoc.conf") {
        out.extend(h.rows("fusesoc", &[("cores", "fusesoc core list", Other)]));
    }
    drives
}

fn languages(h: &Here, out: &mut Vec<Task>) {
    let simple: &[(&[&str], &'static str, &[Row])] = &[
        (&["meson.build"], "meson", &[("build", "meson setup build --reconfigure && meson compile -C build", Build), ("test", "meson test -C build", Test)]),
        (&["MODULE.bazel", "WORKSPACE", "WORKSPACE.bazel"], "bazel", &[("build", "bazel build //...", Build), ("test", "bazel test //...", Test)]),
        (&["build.ninja"], "ninja", &[("build", "ninja", Build), ("clean", "ninja -t clean", Other)]),
        (&["SConstruct"], "scons", &[("build", "scons", Build), ("clean", "scons --clean", Other)]),
        (&["xmake.lua"], "xmake", &[("build", "xmake", Build), ("run", "xmake run", Run), ("test", "xmake test", Test)]),
        (&["Package.swift"], "swift", &[("build", "swift build", Build), ("run", "swift run", Run), ("test", "swift test", Test)]),
        (&["build.zig"], "zig", &[("build", "zig build", Build), ("run", "zig build run", Run), ("test", "zig build test", Test)]),
        (&["mix.exs"], "mix", &[("compile", "mix compile", Build), ("test", "mix test", Test), ("get packages", "mix deps.get", Other), ("shell", "iex -S mix", Other)]),
        (&["build.sbt"], "sbt", &[("compile", "sbt compile", Build), ("run", "sbt run", Run), ("test", "sbt test", Test)]),
        (&["stack.yaml"], "stack", &[("build", "stack build", Build), ("test", "stack test", Test)]),
        (&["dune-project"], "dune", &[("build", "dune build", Build), ("test", "dune test", Test)]),
        (&["rebar.config"], "rebar3", &[("compile", "rebar3 compile", Build), ("test", "rebar3 eunit", Test), ("shell", "rebar3 shell", Other)]),
        (&["gleam.toml"], "gleam", &[("build", "gleam build", Build), ("run", "gleam run", Run), ("test", "gleam test", Test)]),
        (&["project.clj"], "lein", &[("build", "lein uberjar", Build), ("run", "lein run", Run), ("test", "lein test", Test)]),
        (&["shard.yml"], "shards", &[("build", "shards build", Build), ("test", "crystal spec", Test)]),
        (&["dub.json", "dub.sdl"], "dub", &[("build", "dub build", Build), ("run", "dub run", Run), ("test", "dub test", Test)]),
        (&["fpm.toml"], "fortran", &[("build", "fpm build", Build), ("run", "fpm run", Run), ("test", "fpm test", Test)]),
        (&["alire.toml"], "alire", &[("build", "alr build", Build), ("run", "alr run", Run), ("test", "alr test", Test)]),
        (&["elm.json"], "elm", &[("build", "elm make src/Main.elm", Build), ("reactor", "elm reactor", Run)]),
        (&["foundry.toml"], "forge", &[("build", "forge build", Build), ("test", "forge test", Test)]),
        (&["Project.toml"], "julia", &[("test", "julia --project -e \"using Pkg; Pkg.test()\"", Test), ("get packages", "julia --project -e \"using Pkg; Pkg.instantiate()\"", Other)]),
        (&["DESCRIPTION"], "r", &[("check", "R CMD check .", Test), ("build", "R CMD build .", Build)]),
        (&["tox.ini"], "tox", &[("test", "tox", Test)]),
        (&["noxfile.py"], "nox", &[("run", "nox", Test)]),
    ];
    for (files, tool, rows) in simple {
        if files.iter().any(|f| h.has(f)) {
            out.extend(h.rows(tool, rows));
        }
    }
    if h.ending(&[".cabal"]).is_some() && !h.has("stack.yaml") {
        out.extend(h.rows("cabal", &[("build", "cabal build", Build), ("run", "cabal run", Run), ("test", "cabal test", Test)]));
    }
    if h.ending(&[".nimble"]).is_some() {
        out.extend(h.rows("nimble", &[("build", "nimble build", Build), ("run", "nimble run", Run), ("test", "nimble test", Test)]));
    }
    if h.ending(&[".sln", ".slnx", ".csproj", ".fsproj", ".vbproj"]).is_some() {
        out.extend(h.rows("dotnet", &[("build", "dotnet build", Build), ("run", "dotnet run", Run), ("test", "dotnet test", Test), ("run, and again on each change", "dotnet watch", Other)]));
    }
    let pub_file = h.text("pubspec.yaml");
    if pub_file.lines().any(|l| l.trim() == "flutter:") {
        out.extend(h.rows("flutter", &[("run", "flutter run", Run), ("test", "flutter test", Test), ("look for mistakes", "flutter analyze", Other), ("build for Android", "flutter build apk", Build), ("devices", "flutter devices", Other)]));
    } else if !pub_file.is_empty() {
        out.extend(h.rows("dart", &[("run", "dart run", Run), ("test", "dart test", Test), ("look for mistakes", "dart analyze", Other)]));
    }
    if h.has("project.godot") {
        out.extend(h.rows("godot", &[("run", "godot --path .", Run), ("editor", "godot --editor --path .", Other)]));
    }
}

fn web(h: &Here, out: &mut Vec<Task>) {
    if h.has("manage.py") {
        out.extend(h.rows("django", &[("run", "python manage.py runserver", Run), ("test", "python manage.py test", Test), ("migrate", "python manage.py migrate", Other), ("make migrations", "python manage.py makemigrations", Other)]));
    }
    if h.has("artisan") {
        out.extend(h.rows("laravel", &[("serve", "php artisan serve", Run), ("test", "php artisan test", Test), ("migrate", "php artisan migrate", Other)]));
    }
    if h.root.join("bin/rails").is_file() {
        out.extend(h.rows("rails", &[("server", "bundle exec rails server", Run), ("test", "bundle exec rails test", Test), ("migrate", "bundle exec rails db:migrate", Other), ("console", "bundle exec rails console", Other)]));
    } else if h.has("Rakefile") {
        let all = if h.has("Gemfile") { "bundle exec rake" } else { "rake" };
        out.push(h.task("rake", "default", all.into(), Build));
        out.push(h.task("rake", "list", format!("{all} --tasks"), Other));
    }
    for (file, command) in [("composer.json", "composer run-script"), ("deno.json", "deno task"), ("deno.jsonc", "deno task")] {
        let Ok(v) = jsonc::parse_jsonc(&h.text(file)) else { continue };
        let (tool, key) = if file == "composer.json" { ("composer", "scripts") } else { ("deno", "tasks") };
        // Composer runs the ones named after its own moments by itself.
        let own = |n: &str| tool == "composer" && (n.starts_with("pre-") || n.starts_with("post-"));
        for n in v.get(key).and_then(Value::as_object).into_iter().flat_map(|o| o.keys()).filter(|n| !own(n)) {
            out.push(h.task(tool, n, format!("{command} {}", quote(h.os, n)), guess(n)));
        }
        if tool == "composer" && h.root.join("vendor/bin/phpunit").exists() && !out.iter().any(|t| t.name == "composer: test") {
            out.push(h.task(tool, "phpunit", "vendor/bin/phpunit".into(), Test));
        }
    }
    if h.has("mkdocs.yml") {
        out.extend(h.rows("mkdocs", &[("serve", "mkdocs serve", Run), ("build", "mkdocs build", Build)]));
    }
    if h.has("hugo.toml") || h.has("hugo.yaml") {
        out.extend(h.rows("hugo", &[("serve", "hugo server", Run), ("build", "hugo", Build)]));
    }
}

/// What stands around the code: containers, machines in a cloud, task files of no language.
fn around(h: &Here, out: &mut Vec<Task>) {
    if ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"].iter().any(|f| h.has(f)) {
        out.extend(h.rows("compose", &[("up", "docker compose up --build", Run), ("down", "docker compose down", Other), ("logs", "docker compose logs --follow", Other)]));
    }
    if h.has("Dockerfile") {
        let name: String = h.root.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default().chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect();
        let name = name.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        out.push(h.task("docker", "build", format!("docker build -t {} .", if name.is_empty() { "app" } else { name }), Build));
    }
    if h.ending(&[".tf"]).is_some() {
        // `apply` changes real machines, so it is for the person to type.
        out.extend(h.rows("terraform", &[("plan", "terraform plan", Build), ("validate", "terraform validate", Test), ("init", "terraform init", Other)]));
    }
    if h.has("skaffold.yaml") {
        out.extend(h.rows("skaffold", &[("dev", "skaffold dev", Run)]));
    }
    if h.has("Snakefile") {
        out.extend(h.rows("snakemake", &[("run", "snakemake --cores all", Run), ("what it would do", "snakemake --dry-run", Other)]));
    }
    for file in ["Taskfile.yml", "Taskfile.yaml"] {
        for n in keys_under(&h.text(file), "tasks:") {
            out.push(h.task("task", &n, format!("task {}", quote(h.os, &n)), guess(&n)));
        }
    }
}

/// `[env:uno]` is `uno`.
fn sections(text: &str, start: &str) -> Vec<String> {
    text.lines().filter_map(|l| Some(l.trim().strip_prefix('[')?.split(']').next()?.strip_prefix(start)?.trim().to_string())).filter(|n| !n.is_empty()).collect()
}

/// The names one step inside a YAML block, read without the rest of YAML.
fn keys_under(text: &str, block: &str) -> Vec<String> {
    let mut lines = text.lines().skip_while(|l| l.trim_end() != block).skip(1).filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let indent = |l: &str| l.len() - l.trim_start().len();
    let Some(first) = lines.next() else { return vec![] };
    let step = indent(first);
    if step == 0 {
        return vec![];
    }
    std::iter::once(first)
        .chain(lines.take_while(|l| indent(l) >= step))
        .filter(|l| indent(l) == step)
        .filter_map(|l| {
            let l = l.trim();
            // `docs:build: make` is the task `docs:build`: the name ends at a colon with a space or nothing after it.
            let end = l.strip_suffix(':').map(str::len).or_else(|| l.find(": "))?;
            Some(l[..end].trim_matches(['"', '\'']).to_string())
        })
        .filter(|n| !n.is_empty() && !n.starts_with('_'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_from_ini_and_yaml() {
        assert_eq!(sections("[platformio]\n[env:uno]\nboard = uno\n[env: esp32 ]\n[env]\n", "env:"), ["uno", "esp32"]);
        assert_eq!(keys_under("version: '3'\ntasks:\n  # first\n  build:\n    cmds: [go build]\n  docs:serve: hugo\n  _hidden:\n  'test':\nvars:\n  a: 1\n", "tasks:"), ["build", "docs:serve", "test"]);
        assert_eq!(keys_under("tasks:\nvars: 1\n", "tasks:"), Vec::<String>::new());
    }
}
