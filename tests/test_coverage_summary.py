"""Regression tests for the production-only LLVM source map."""
from contextlib import chdir, redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import coverage_summary as coverage


SAMPLE = '''fn first() {}
#[cfg(test)]
pub(super) async fn test_handler<'a>(input: &'a str) {
    let _ = (input, "}", r###"{ #[cfg(test)] }"###, '{');
    /* } /* nested */ { */
}
fn middle() {
    #[cfg(test)]
    let address = if cfg!(test) { "{" } else { "}" };
    call();
}
#[cfg(test)]
#[path = "../tests/cases/test.rs"]
mod helpers;
fn after() {}
#[cfg(test)]
mod tests {
    fn pure_test() {}
}
fn last() {}
'''


class MappingTests(unittest.TestCase):
    def test_test_wrappers_are_not_end_of_production(self):
        _, ignored = coverage.production_source(SAMPLE)
        expected = set(range(2, 7)) | {8, 9} | set(range(12, 15)) | set(range(16, 20))
        self.assertEqual(ignored, expected)

    def test_macro_constants_nested_comments_and_test_only_fields(self):
        rust = '''
#[cfg(test)]
tokio::task_local! { static STATE: usize; }
#[cfg(test)]
pub(crate) const SHELL: &str = r##"
fn fake() {
    echo 'unbalanced }'
"##;
struct Policy {
    #[cfg(test)]
    fixture: Option<(usize, String)>,
    live: bool,
}
// #[cfg(test)] fn fake() {}
/* fn fake() {} /* #[cfg(test)] */ */
pub fn real() {
    #[cfg(test)]
    if let Some(_) = run(|_| { true }) {
        return;
    }
    use_actual_settings();
}
'''
        lines, ignored = coverage.production_source(rust)
        measured = [line.strip() for n, line in enumerate(lines, 1) if n not in ignored and line.strip()]
        self.assertEqual(measured, ["struct Policy {", "live: bool,", "}", "pub fn real() {",
                                    "use_actual_settings();", "}"])

    def test_telegram_functions_after_a_test_only_wrapper_remain_in_the_report(self):
        file = Path(__file__).resolve().parents[1] / "src" / "telegram.rs"
        lines, ignored = coverage.production_source(file.read_text(encoding="utf-8"))
        source = "\n".join(line for n, line in enumerate(lines, 1) if n not in ignored)
        self.assertIn("fn telegram(", source)
        self.assertIn("fn projects_for(", source)
        self.assertNotIn("fn telegram_answer(", source)

    def test_both_llvm_reports_use_the_same_source_ranges_and_keep_uncovered_code(self):
        lcov = """SF:/build/arivo/src/demo.rs
FN:1,first
FN:3,test_handler
FN:7,middle
FN:15,after
FN:18,pure_test
FN:20,last
FNDA:1,first
FNDA:1,test_handler
FNDA:0,middle
FNDA:1,after
FNDA:1,pure_test
FNDA:1,last
DA:1,1
DA:3,1
DA:7,0
DA:9,1
DA:15,1
DA:18,1
DA:20,1
end_of_record
"""
        with TemporaryDirectory() as work, chdir(work):
            Path("src").mkdir()
            Path("src/demo.rs").write_text(SAMPLE, encoding="utf-8")
            output = StringIO()
            with redirect_stdout(output):
                coverage.production(StringIO(lcov))
                with self.assertRaises(SystemExit):
                    coverage.functions(StringIO(lcov), require_all=True)
            self.assertIn("| demo.rs | 3 | 4 | 75.0% |", output.getvalue())
            self.assertIn("Executed **3/4** declarations", output.getvalue())
            self.assertIn("demo.rs:7", output.getvalue())
            self.assertNotIn("pure_test", output.getvalue())
            with redirect_stdout(StringIO()):
                coverage.functions(StringIO(lcov.replace("FNDA:0,middle", "FNDA:1,middle")), require_all=True)


if __name__ == "__main__":
    unittest.main()
