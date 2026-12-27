"""Regression tests with synthetic paper and marks; never touches user scans."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import cv2
import numpy as np

SCRIPT = Path(__file__).with_name("remove-signature.py")


class RemovalTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.image = np.full((180, 280, 3), 243, np.uint8)
        self.image[12:21, 10:90] = 0
        self.image[65:70, 125:156] = [100, 32, 22]
        self.input = self.root / "paper.png"
        self.out = self.root / "result.png"
        self.assertTrue(cv2.imwrite(str(self.input), self.image))

    def command(self, *args):
        return subprocess.run([sys.executable, "-B", str(SCRIPT), str(self.input), *args],
                              capture_output=True, text=True)

    def test_automatic_mark_selection_stays_inside_roi(self):
        mask = self.root / "mask.png"
        result = self.command("--auto", "--rect", "75,60,165,100", "--debug-mask", str(mask),
                              "-o", str(self.out))
        self.assertEqual(result.returncode, 0, result.stderr)
        selected = cv2.imread(str(mask), cv2.IMREAD_GRAYSCALE)
        self.assertEqual(selected[66, 130], 255)
        self.assertEqual(selected[120, 120], 0)
        self.assertFalse(selected[:60].any())
        out = cv2.imread(str(self.out))
        np.testing.assert_array_equal(out[:60], self.image[:60])
        self.assertGreater(out[67, 140].min(), 220)

    def test_invalid_or_blank_roi_never_selects_the_whole_page(self):
        for box in ("400,300,20,20", "50,50,-5,10", "0,100,60,50"):
            result = self.command("--rect", box, "--auto", "-o", str(self.out))
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(self.out.exists())

    def test_wide_mask_does_not_produce_black_patch(self):
        result = self.command("--rect", "75,60,165,100", "-o", str(self.out))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertGreater(cv2.imread(str(self.out))[110, 150].min(), 215)

    def test_original_and_existing_destinations_are_preserved(self):
        original = self.input.read_bytes()
        self.out.write_bytes(b"reserved")
        for destination in (self.out, self.input):
            result = self.command("--rect", "60,60,140,20", "-o", str(destination))
            self.assertNotEqual(result.returncode, 0)
        self.assertEqual(original, self.input.read_bytes())
        self.assertEqual(self.out.read_bytes(), b"reserved")


if __name__ == "__main__":
    unittest.main()
