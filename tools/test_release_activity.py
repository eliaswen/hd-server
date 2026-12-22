"""Regression checks for the release notes' work breakdown."""

import unittest

import release_activity as activity


class ActivityTests(unittest.TestCase):
    def test_categories_come_from_prefixes(self):
        for subject, label in (
            ("feat: a", "Features"),
            ("feat(cli)!: a", "Features"),
            ("fix: a", "Fixes"),
            ("docs(progress): a", "Documentation"),
            ("ci(release): a", "CI and builds"),
            ("Fix something", "Other"),
            ("wip: a", "Other"),
        ):
            with self.subTest(subject=subject):
                self.assertEqual(activity.category(subject), label)

    def test_release_and_bot_commits_are_not_counted(self):
        log = (
            "a\tSomeone\tfeat: a\n"
            "b\tSomeone\tRelease 1.0.0\n"
            "c\tgithub-actions[bot]\tdocs(progress): regenerate progress pages\n"
        )
        lines = activity.parse_lines("@a\n\n3\t1\tsrc/a.rs\n-\t-\timage.png\n2\t0\tsrc/b.rs\n@b\n\n1\t1\tCargo.toml\n")
        self.assertEqual(activity.collect(log, lines), {"Features": [1, 5, 1]})

    def test_bars_fill_the_width_and_keep_small_values(self):
        for values in ([1, 1, 1], [1000, 1, 1], [5], [7, 0, 3]):
            with self.subTest(values=values):
                result = activity.cells(values)
                self.assertEqual(sum(result), activity.BAR_WIDTH)
                self.assertEqual([n > 0 for n in result], [v > 0 for v in values])
        self.assertEqual(activity.cells([0, 0]), [0, 0])

    def test_render(self):
        text = activity.render({"Fixes": [1, 2, 3], "Features": [3, 10, 0]})
        self.assertIn("| 🟩 Features | 3 | 75% | +10 | −0 | 67% |", text)
        self.assertIn("| **Overall** | **4** | **100%** | **+12** | **−3** | **100%** |", text)
        self.assertEqual(activity.render({}), "")

    def test_release_ranges(self):
        tags = ["0.1.0", "nightly", "0.2.0"]
        self.assertEqual(activity.release_ranges(tags, "HEAD", False), ["0.1.0..0.2.0", "0.2.0..HEAD"])
        self.assertEqual(activity.release_ranges(tags, "0.2.0", True), ["0.1.0..0.2.0"])
        self.assertEqual(activity.release_ranges([], "HEAD", False), [])

    def test_average_counts_absent_categories_as_zero(self):
        current = {"Features": [3, 10, 0]}
        text = activity.render_average(current, [{"Fixes": [1, 2, 3]}, current])
        self.assertIn("| 🟩 Features | 3 | 1.5 | 10 | 5 |", text)
        self.assertIn("| 🟥 Fixes | 0 | 0.5 | 0 | 2 |", text)
        self.assertIn("| **Overall** | **3** | **2.0** | **10** | **8** |", text)


if __name__ == "__main__":
    unittest.main()
