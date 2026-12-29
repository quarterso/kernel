mod common;

use common::{Folder, needs};
use quarter_cdev::format::{clang_format, style_for};

const MESSY: &str = "#include <stdio.h>\nint main( void ){\nif(1){puts(\"hé\");}\nreturn 0;}";

#[test]
fn the_default_and_the_projects_own_style() {
    if !needs(&["clang-format"]) {
        return;
    }
    let folder = Folder::new();
    let path = folder.0.join("not saved.c");
    let style = style_for(&path);
    if style.file.is_none() {
        assert!(style.name.contains("default"));
        let new = clang_format(MESSY, &path).unwrap();
        assert!(
            new.contains(
                "int main(void) {\n    if (1) {\n        puts(\"hé\");\n    }\n    return 0;\n}"
            ),
            "{new}"
        );
        assert_eq!(clang_format(&new, &path).unwrap(), new);
    }
    let file = folder.write(".clang-format", "BasedOnStyle: LLVM\nIndentWidth: 3\n");
    assert_eq!(style_for(&path).file, Some(file));
    assert!(
        clang_format(MESSY, &path)
            .unwrap()
            .contains("\n   return 0;")
    );
    assert_eq!(clang_format("", &path).unwrap(), "");

    folder.write(".clang-format", "IndentWidth: many\n");
    let wrong = clang_format(MESSY, &path).unwrap_err();
    assert!(wrong.contains("clang-format did not work"), "{wrong}");
}
