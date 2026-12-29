//! make under its other names. The GNU make manual, "Summary of Options", `-w`: make prints
//! "Entering directory" and "Leaving directory" under the name it was started by, so Homebrew's and BSD's `gmake`
//! and MinGW's `mingw32-make` write their own name there.
//! https://www.gnu.org/software/make/manual/html_node/Options-Summary.html

use std::path::Path;

use quarter_cdev::build::read;

#[cfg(unix)]
#[test]
fn a_file_is_found_in_the_folder_gmake_went_into() {
    for make in ["make", "gmake", "mingw32-make"] {
        let output = format!(
            "{make}[1]: Entering directory '/work/asgn/lib'\n\
             list.c:7:5: error: unknown type name 'Nod'\n\
             {make}[1]: Leaving directory '/work/asgn/lib'\n\
             main.c:3:1: error: unknown type name 'Lst'\n"
        );
        let found = read(&output, Path::new("/work/asgn"));
        let places: Vec<(&Path, u32)> = found.iter().map(|d| (d.path.as_path(), d.line)).collect();
        assert_eq!(
            places,
            [(Path::new("/work/asgn/lib/list.c"), 7), (Path::new("/work/asgn/main.c"), 3)],
            "with {make}"
        );
    }
}
