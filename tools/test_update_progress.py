"""Regression checks for percentage scoring and generated progress indicators."""

import copy
import re
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

import update_progress as progress


class ProgressTests(unittest.TestCase):
    def test_percentage_validation_and_legacy_statuses(self):
        for value in (0, 1, 37, 99, 100):
            with self.subTest(value=value):
                item = {"progress": value}
                progress.normalize_progress("test", item)
                expected = "missing" if value == 0 else "done" if value == 100 else "partial"
                self.assertEqual(item["status"], expected)
                self.assertEqual(item["progress"], value)
        for invalid in (-1, 101, 2.5, True, "50", None):
            with self.subTest(invalid=invalid), self.assertRaises(SystemExit):
                progress.normalize_progress("test", {"progress": invalid})
        for status, value in (("done", 100), ("partial", 50), ("missing", 0)):
            item = {"status": status}
            progress.normalize_progress("legacy", item)
            self.assertEqual(item["progress"], value)
        with self.assertRaises(SystemExit):
            progress.normalize_progress("test", {"status": "done", "progress": 10})
        with self.assertRaises(SystemExit):
            progress.normalize_progress("test", {"status": "na", "progress": 0})

    def test_partial_values_and_exclusions_affect_the_average(self):
        items = [{"progress": 10}, {"progress": 70}, {"status": "na"}]
        for item in items:
            progress.normalize_progress("test", item)
        counts = progress.item_counts(items)
        self.assertEqual(progress.percent(counts), 40)
        self.assertEqual(progress.tracked(counts), 2)
        shares = progress.completion_shares(counts)
        self.assertAlmostEqual(shares["partial"], 0.4)
        self.assertAlmostEqual(shares["missing"], 0.6)
        self.assertEqual(len(progress.bar(counts)), progress.BAR_WIDTH)

    def make_model(self, root):
        data = root / "docs/progress"
        data.mkdir(parents=True)
        technical = root / "docs/technical"
        technical.mkdir()
        (technical / "end-client-turn-commands.md").write_text("")
        (technical / "messages.md").write_text("## All message classes\n")
        (data / "features.toml").write_text('''[[section]]
title = "Example"
[[section.feature]]
name = "First"
progress = 10
[[section.feature]]
name = "Second"
progress = 70
''')
        (data / "commands.toml").write_text('1 = { progress = 20 }\n2 = { progress = 80 }\n')
        (data / "messages.toml").write_text('10001 = { progress = 90 }\n')
        (data / "overall.toml").write_text('[weights]\nfeatures = 50\ncommands = 30\nmessages = 20\n')
        return progress.Model(root)

    def test_all_three_parts_contribute_to_overall_and_release_notes(self):
        with tempfile.TemporaryDirectory() as temp:
            model = self.make_model(Path(temp))
            # 40 * .5 + 50 * .3 + 90 * .2 = 53; all rows are still partial.
            self.assertEqual(progress.overall_percent(model), 53)
            self.assertEqual(progress.percent(model.overall()), 53)
            before = copy.deepcopy(model)
            model.sections[0]["feature"][0]["progress"] = 90
            self.assertEqual(progress.overall_percent(model), 73)
            notes = progress.release_notes(model, before, "new", "old")
            self.assertIn("10% → 90% First", notes)
            self.assertIn("53% → 73%", notes)

    def test_rings_and_tables_preserve_arbitrary_percentages(self):
        with tempfile.TemporaryDirectory() as temp:
            model = self.make_model(Path(temp))
            self.assertIn("![10%](progress/percent/10.svg)", progress.progress_page(model))
            self.assertIn("![20%](percent/20.svg)", progress.commands_page(model))
            self.assertIn("![90%](percent/90.svg)", progress.messages_page(model))
        for value in range(101):
            svg = ET.fromstring(progress.ring_svg(value))
            self.assertEqual(svg.attrib["role"], "img")
            self.assertIn(f"{value}% implemented", "".join(svg.itertext()))
            self.assertEqual(svg.find("{http://www.w3.org/2000/svg}text").text, str(value))
        self.assertEqual(progress.progress_ring({"status": "na"}, ""), "➖")

    def test_bar_labels_add_to_one_hundred(self):
        markup = "\n".join(progress.svg_bar(
            0, 0, 800, 28, {"done": 0.165, "partial": 0.119, "missing": 0.716}, True
        ))
        labels = [int(value) for value in re.findall(r'>(\d+)%</text>', markup)]
        self.assertEqual(sum(labels), 100)
        self.assertEqual(sum(labels[:2]), 28)

    def test_ring_colors_follow_the_full_progress_range(self):
        for value, color in ((0, "#dc2626"), (33, "#ea580c"),
                             (66, "#eab308"), (100, "#16a34a")):
            self.assertEqual(progress.progress_color(value), color)
            svg = ET.fromstring(progress.ring_svg(value))
            circles = svg.findall("{http://www.w3.org/2000/svg}circle")
            self.assertEqual(circles[1].attrib["stroke"], color)
            self.assertEqual(circles[1].attrib["stroke-linecap"], "round")
            self.assertEqual(circles[1].attrib["opacity"], "0" if value == 0 else "1")
        self.assertNotEqual(progress.progress_color(10), progress.progress_color(20))
        self.assertNotEqual(progress.progress_color(80), progress.progress_color(90))


if __name__ == "__main__":
    unittest.main()
