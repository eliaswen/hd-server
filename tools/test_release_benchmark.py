"""Checks for the release notes' benchmark section."""

import unittest

import release_benchmark as benchmark


def report(walls, digest="abc", **overrides) -> dict:
    """A report as `hd-server --benchmark-json` writes it."""
    data = {
        "server_version": "0.5.4",
        "benchmark": "tools/benchmarks/turns.json",
        "benchmark_digest": digest,
        "runs": len(walls),
        "scenarios": 87,
        "areas": {"farm": 74, "Greg": 6, "lake": 5, "town": 2},
        "turns": 1205,
        "commands": 1784,
        "wall_secs": walls,
        "replay_secs": 8.75,
        "checksum_secs": 0.09,
        "validate_secs": 2.15,
        "setup_secs": 1.07,
        "turn_micros": {"mean": 9120.0, "p50": 3360, "p95": 28410, "p99": 100080, "max": 303250},
        "notes": {"rejected": 19, "partial": 7},
        "undecodable": 0,
        "checksum_matched": 1168,
        "checksum_recovered": 16,
        "checksum_unsolved": 0,
        "checksum_unchecked": 21,
        "skipped": [],
        "failures": [],
        "messages": [],
        "command_types": {"1": {"name": "Plant crop", "commands": 150, "notes": 0}},
        "results": [],
    }
    data.update(overrides)
    return data


class BenchmarkTests(unittest.TestCase):
    def test_figures_come_from_the_fastest_run(self):
        now = benchmark.figures(report([12.1, 11.5, 11.9]))
        self.assertEqual(now["runs"], 3)
        self.assertEqual(now["wall"], 11.5)
        self.assertAlmostEqual(now["turns_per_s"], 1205 / 11.5)
        self.assertAlmostEqual(now["commands_per_s"], 1784 / 11.5)
        self.assertEqual((now["p50"], now["p95"]), (3.36, 28.41))
        self.assertEqual((now["types"], now["notes"], now["failures"]), (1, 26, 0))
        with self.assertRaises(ValueError):
            benchmark.figures({"turns": 1})
        with self.assertRaises(ValueError):
            benchmark.figures(report([]))

    def test_change_names_the_direction_that_matters(self):
        self.assertEqual(benchmark.change(12.1, 11.2, True), "−7.4% faster")
        self.assertEqual(benchmark.change(11.2, 12.1, True), "+8.0% slower")
        self.assertEqual(benchmark.change(110, 122.5, False), "+11.4%")
        self.assertEqual(benchmark.change(122.5, 110, False), "−10.2%")
        self.assertEqual(benchmark.change(10, 10.001, True), "±0%")
        self.assertEqual(benchmark.change(0, 5, True), "—")

    def test_cells(self):
        self.assertEqual(benchmark.cell(3.36, "ms"), "3.4 ms")
        self.assertEqual(benchmark.cell(284.1, "ms"), "284 ms")
        self.assertEqual(benchmark.cell(8.75, "s"), "8.75 s")
        self.assertEqual(benchmark.cell(12.08, "s"), "12.1 s")
        self.assertEqual(benchmark.cell(110.4, ""), "110")

    def test_first_release(self):
        text = benchmark.render(benchmark.figures(report([12.08])), None, "0.5.4", "previous")
        self.assertIn("Replaying the 1,205 turns (1,784 commands, 1 command types)", text)
        self.assertIn("87 scenarios (74 farm, 6 Greg, 5 lake, 2 town)", text)
        self.assertIn("| | 0.5.4 |\n| --- | ---: |\n| Wall time | **12.1 s** |", text)
        self.assertIn("| Median turn | **3.4 ms** |", text)
        self.assertIn("_First release with a benchmark report._", text)
        self.assertIn("Turn checksums: 1,168 matched, 16 recovered, 0 unsolved. Replay notes: 26 (1.5% of commands).", text)
        self.assertNotIn("Change", text)

    def test_comparable_releases(self):
        now = benchmark.figures(report([11.2], replay_secs=8.6, validate_secs=2.0))
        before = benchmark.figures(report([12.1]))
        text = benchmark.render(now, before, "0.5.4", "0.5.3", "https://example.net/report.json")
        self.assertIn("| | 0.5.3 | 0.5.4 | Change |", text)
        self.assertIn("| Wall time | 12.1 s | **11.2 s** | −7.4% faster |", text)
        self.assertIn("| Turns per second | 100 | **108** | +8.0% |", text)
        self.assertIn("Both releases replayed the same benchmark file (sha1 `abc`).", text)
        self.assertNotIn("not directly comparable", text)
        self.assertIn("[Full report](https://example.net/report.json)", text)

    def test_changed_benchmark_file(self):
        now = benchmark.figures(report([11.2], digest="def", failures=[["a", "panicked"]]))
        before = benchmark.figures(report([12.1], digest="abc"))
        text = benchmark.render(now, before, "0.5.4", "0.5.3")
        self.assertIn("the figures are not directly comparable", text)
        self.assertIn("⚠️ 1 scenario stopped early.", text)
        self.assertNotIn("[Full report]", text)


class HardwareTests(unittest.TestCase):
    MACHINE = {"cpu": "Some CPU", "threads": 4, "memory_kib": 16 * 1024 * 1024, "os": "linux", "arch": "x86_64"}

    def section(self, now, before):
        return benchmark.render(benchmark.figures(now), benchmark.figures(before), "2", "1")

    def test_hardware_is_named_and_a_change_flagged(self):
        now = report([12.0], hardware=self.MACHINE)
        other = report([12.0], hardware={**self.MACHINE, "cpu": "Other CPU"})
        text = self.section(now, other)
        self.assertIn("Hardware: Some CPU, 4 threads, 16 GiB RAM, linux x86_64.", text)
        self.assertIn("1 ran on different hardware: Other CPU", text)
        self.assertNotIn("different hardware", self.section(now, now))

    def test_reports_without_hardware_still_render(self):
        text = self.section(report([12.0]), report([12.0]))
        self.assertNotIn("Hardware:", text)


if __name__ == "__main__":
    unittest.main()
