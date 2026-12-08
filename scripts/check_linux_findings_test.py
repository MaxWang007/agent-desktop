import importlib.util
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).with_name("check-linux-findings.py")
SPEC = importlib.util.spec_from_file_location("check_linux_findings", MODULE_PATH)
CHECKER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHECKER)

GOOD = "| P2-1 | probe | dbus | app | claim | measured | CONFIRMS | action |"
PIPE_IN_CODE = "| P2-2 | probe | dbus | app | claim | measured `a | b` | CONFIRMS | action |"


class SplitCellsTests(unittest.TestCase):
    def test_a_well_formed_row_has_eight_cells(self):
        self.assertEqual(len(CHECKER.split_cells(GOOD)), 8)

    def test_a_pipe_inside_a_code_span_splits_the_cell_like_github(self):
        self.assertEqual(len(CHECKER.split_cells(PIPE_IN_CODE)), 9)

    def test_an_escaped_pipe_stays_in_its_cell(self):
        row = GOOD.replace("measured", "a \\| b")
        self.assertEqual(len(CHECKER.split_cells(row)), 8)

    def test_a_planted_row_with_a_pipe_in_a_code_span_is_reported(self):
        ledger = "| id | a | b | c | d | e | f | g |\n|---|---|---|---|---|---|---|---|\n" + PIPE_IN_CODE + "\n"
        rows, _ = CHECKER.table_rows(ledger)
        problems = CHECKER.check_row(rows[0][1])
        self.assertEqual(problems, ["expected 8 cells, found 9"])


if __name__ == "__main__":
    unittest.main()
