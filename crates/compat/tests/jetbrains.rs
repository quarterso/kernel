//! Run configurations, in the form the IDEs save them.

mod common;

use common::Dir;
use quarter_compat::{Os, TaskGroup, TaskSource};

fn config(body: &str) -> String {
    format!("<component name=\"ProjectRunConfigurationManager\">\n{body}\n</component>")
}

/// The command of the only task, with the folder's path as `ROOT`.
fn command(body: &str, os: Os, more: &[(&str, &str)]) -> String {
    let d = Dir::new(&[(".run/a.run.xml", &config(body))]);
    more.iter().for_each(|(f, t)| d.write(f, t.as_bytes()));
    let p = d.load(os);
    let t = p.tasks.iter().find(|t| t.source == TaskSource::JetBrains).unwrap_or_else(|| panic!("{:?}", p.notes));
    d.short(&t.command)
}

#[test]
fn cargo() {
    let xml = r#"<configuration default="false" name="Run amp" type="CargoCommandRunConfiguration" factoryName="Cargo Command">
    <option name="buildProfileId" value="dev" />
    <option name="command" value="run --package amp --bin amp -- --gain &quot;2 dB&quot;" />
    <option name="workingDirectory" value="file://$PROJECT_DIR$/fw" />
    <envs><env name="LOG" value="$PROJECT_DIR$/log" /></envs>
    <option name="channel" value="NIGHTLY" />
    <option name="allFeatures" value="true" />
    <option name="backtrace" value="SHORT" />
    <method v="2"><option name="CARGO.BUILD_TASK_PROVIDER" enabled="true" />
      <option name="RunConfigurationTask" enabled="true" run_configuration_name="gen" run_configuration_type="ShConfigurationType" /></method>
  </configuration>"#;
    let d = Dir::new(&[(".idea/runConfigurations/Run_amp.xml", &config(xml))]);
    let p = d.load(Os::Linux);
    let t = &p.tasks[0];
    assert_eq!(t.command, "cargo +nightly run --all-features --package amp --bin amp -- --gain '2 dB'");
    assert_eq!((t.name.as_str(), t.group, &t.cwd), ("Run amp", TaskGroup::Run, &d.0.join("fw")));
    assert_eq!(
        t.env.iter().map(|(k, v)| (k.as_str(), d.short(v))).collect::<Vec<_>>(),
        [("LOG", "ROOT/log".to_string()), ("RUST_BACKTRACE", "1".into())]
    );
    assert_eq!(t.depends_on, ["gen"]);
    assert_eq!(p.launches[0].args[0], "+nightly");
}

#[test]
fn python() {
    let xml = |module: &str, script: &str, sdk: &str| {
        format!(
            r#"<configuration name="sim" type="PythonConfigurationType" factoryName="Python"><module name="amp" />
    <option name="INTERPRETER_OPTIONS" value="-X dev" /><option name="SDK_HOME" value="{sdk}" /><option name="WORKING_DIRECTORY" value="$PROJECT_DIR$" />
    <option name="IS_MODULE_SDK" value="true" /><option name="SCRIPT_NAME" value="{script}" /><option name="PARAMETERS" value="--f &quot;1 kHz&quot;" />
    <option name="MODULE_MODE" value="{module}" /></configuration>"#
        )
    };
    assert_eq!(
        command(&xml("false", "$PROJECT_DIR$/sim.py", ""), Os::Linux, &[]),
        "python3 -X dev 'ROOT/sim.py' --f '1 kHz'"
    );
    assert_eq!(command(&xml("true", "amp.sim", ""), Os::Windows, &[]), "python -X dev -m amp.sim --f \"1 kHz\"");
    assert_eq!(
        command(&xml("false", "sim.py", ""), Os::Linux, &[("venv/bin/python", "")]),
        "'ROOT/venv/bin/python' -X dev sim.py --f '1 kHz'"
    );
    let tests = |ty: &str, target: &str| {
        format!(
            r#"<configuration name="t" type="tests" factoryName="py.test"><option name="WORKING_DIRECTORY" value="$PROJECT_DIR$" />
    <option name="_new_keywords" value="&quot;&quot;" /><option name="_new_additionalArguments" value="&quot;-q&quot;" />
    <option name="_new_target" value="&quot;{target}&quot;" /><option name="_new_targetType" value="&quot;{ty}&quot;" /></configuration>"#
        )
    };
    assert_eq!(command(&tests("PATH", "$PROJECT_DIR$/tests"), Os::Linux, &[]), "python3 -m pytest 'ROOT/tests' -q");
    assert_eq!(
        command(&tests("PYTHON", "tests.test_amp.TestGain.test_db"), Os::Linux, &[("tests/test_amp.py", "")]),
        "python3 -m pytest tests/test_amp.py::TestGain::test_db -q"
    );
}

#[test]
fn other_kinds() {
    let npm = r#"<configuration name="dev" type="js.build_tools.npm"><package-json value="$PROJECT_DIR$/web/package.json" /><command value="run" />
    <scripts><script value="dev" /></scripts><arguments value="--host" /><node-interpreter value="project" /><envs /></configuration>"#;
    assert_eq!(command(npm, Os::Linux, &[("web/package-lock.json", "")]), "npm run dev -- --host");
    assert_eq!(command(npm, Os::Linux, &[("web/pnpm-lock.yaml", "")]), "pnpm run dev --host");
    let sh = r#"<configuration name="x" type="ShConfigurationType"><option name="SCRIPT_TEXT" value="echo $HOME | wc" /><option name="EXECUTE_SCRIPT_FILE" value="false" /></configuration>"#;
    assert_eq!(command(sh, Os::Linux, &[]), "echo $HOME | wc");
    let file = r#"<configuration name="x" type="ShConfigurationType"><option name="SCRIPT_PATH" value="$PROJECT_DIR$/go.sh" /><option name="SCRIPT_OPTIONS" value="-a b" />
    <option name="INTERPRETER_PATH" value="/bin/zsh" /><option name="EXECUTE_SCRIPT_FILE" value="true" /></configuration>"#;
    assert_eq!(command(file, Os::Linux, &[]), "/bin/zsh 'ROOT/go.sh' -a b");
    let make = r#"<configuration name="all" type="MAKEFILE_TARGET_RUN_CONFIGURATION"><makefile filename="$PROJECT_DIR$/Makefile" target="all" workingDirectory="" arguments="-j4"><envs /></makefile></configuration>"#;
    assert_eq!(command(make, Os::Linux, &[]), "make all -j4");
    let gradle = r#"<configuration name="b" type="GradleRunConfiguration"><ExternalSystemSettings><option name="externalProjectPath" value="$PROJECT_DIR$" />
    <option name="scriptParameters" value="--info" /><option name="taskNames"><list><option value="clean" /><option value=":app:build" /></list></option></ExternalSystemSettings></configuration>"#;
    assert_eq!(command(gradle, Os::Linux, &[("gradlew", "")]), "./gradlew clean :app:build --info");
    let maven = r#"<configuration name="p" type="MavenRunConfiguration"><MavenSettings><option name="myRunnerParameters"><MavenRunnerParameters><option name="goals"><list><option value="clean" /><option value="package" /></list></option>
    <option name="workingDirPath" value="$PROJECT_DIR$" /></MavenRunnerParameters></option></MavenSettings></configuration>"#;
    assert_eq!(command(maven, Os::Linux, &[]), "mvn clean package");
    let java = r#"<configuration name="Main" type="Application" factoryName="Application"><option name="MAIN_CLASS_NAME" value="app.Main" /><option name="PROGRAM_PARAMETERS" value="a b" /></configuration>"#;
    assert_eq!(
        command(java, Os::Linux, &[("pom.xml", "<project/>")]),
        "mvn compile exec:java -Dexec.mainClass=app.Main '-Dexec.args=a b'"
    );
    let go = r#"<configuration name="srv" type="GoApplicationRunConfiguration" factoryName="Go Application"><working_directory value="$PROJECT_DIR$" /><parameters value="-p 80" /><kind value="PACKAGE" />
    <package value="example.com/srv" /><directory value="$PROJECT_DIR$" /></configuration>"#;
    assert_eq!(command(go, Os::Linux, &[]), "go run example.com/srv -p 80");
}

#[test]
fn cmake_builds_in_clions_folder() {
    let xml = r#"<configuration name="amp" type="CMakeRunConfiguration" factoryName="Application" PROGRAM_PARAMS="-n 3" PASS_PARENT_ENVS_2="true" PROJECT_NAME="amp" TARGET_NAME="amp" CONFIG_NAME="Debug" RUN_TARGET_PROJECT_NAME="amp" RUN_TARGET_NAME="amp"><method v="2" /></configuration>"#;
    let cmake = ("CMakeLists.txt", "add_executable(amp main.c)");
    assert_eq!(
        command(xml, Os::Linux, &[cmake]),
        "cmake -S . -B cmake-build-debug -DCMAKE_BUILD_TYPE=Debug && cmake --build cmake-build-debug --target amp && cd 'ROOT/cmake-build-debug' && 'ROOT/cmake-build-debug/amp' -n 3"
    );
    let d = Dir::new(&[(".run/a.run.xml", &config(xml))]);
    assert_eq!(
        d.load(Os::Linux).tasks[0].warning.as_deref(),
        Some("The top CMakeLists.txt does not name amp, so the program may be in a folder below cmake-build-debug.")
    );
}

#[test]
fn shared_configurations_win_and_the_rest_is_explained() {
    let sh = |text: &str| {
        format!(
            r#"<configuration name="go" type="ShConfigurationType"><option name="SCRIPT_TEXT" value="{text}" /><option name="EXECUTE_SCRIPT_FILE" value="false" /></configuration>"#
        )
    };
    let private = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4"><component name="ChangeListManager"><list default="true" /></component>
  <component name="RunManager" selected="Shell.go">{}
    <configuration default="true" type="PythonConfigurationType" factoryName="Python"><option name="SCRIPT_NAME" value="" /></configuration>
    <configuration name="both" type="CompoundRunConfigurationType"><toRun name="go" type="ShConfigurationType" /><toRun name="gone" type="X" /></configuration>
    <configuration name="img" type="docker-deploy" factoryName="dockerfile" />
    <configuration name="odd" type="ShConfigurationType"><option name="SCRIPT_TEXT" value="echo $SelectedText$" /><option name="EXECUTE_SCRIPT_FILE" value="false" /></configuration>
    <configuration name="open" type="ShConfigurationType"><option name="SCRIPT_PATH" value="$FilePath$" /></configuration>
  </component></project>"#,
        sh("private")
    );
    let d = Dir::new(&[(".run/go.run.xml", &config(&sh("shared"))), (".idea/workspace.xml", &private)]);
    let p = d.load(Os::Linux);
    assert_eq!(
        p.tasks.iter().map(|t| (t.name.as_str(), t.command.as_str())).collect::<Vec<_>>(),
        [("go", "shared"), ("both", ""), ("odd", "echo $SelectedText$"), ("open", "'${file}'")]
    );
    assert_eq!(
        p.task("both").unwrap().warning.as_deref(),
        Some("The IDE starts these at the same time. Depends on \"gone\", which does not exist.")
    );
    assert_eq!(
        p.task("odd").unwrap().warning.as_deref(),
        Some("$SelectedText$ is a JetBrains macro Kernel does not fill in.")
    );
    assert_eq!(p.task("open").unwrap().missing(), ["file"]);
    assert_eq!(
        p.notes,
        ["Skipped \"img\" in .idea/workspace.xml: Kernel does not know configurations of type docker-deploy."]
    );
}

#[test]
fn hostile_xml() {
    let bomb = "<!DOCTYPE x [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;\">]><component>&b;</component>";
    let deep = "<a>".repeat(200_000);
    let d = Dir::new(&[
        (".run/a.run.xml", bomb),
        (".run/b.run.xml", &deep),
        (".run/c.run.xml", "<component><configuration name=\"x\" type=\"CargoCommandRunConfiguration\"/></component>"),
    ]);
    let notes = d.load(Os::Linux).notes;
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes[0].starts_with("Skipped .run/a.run.xml: XML with DTD detected"), "{}", notes[0]);
    assert_eq!(notes[2], "Skipped \"x\" in .run/c.run.xml: it has no command.");
}
