import unittest

from slugify import slugify


class SlugifyTest(unittest.TestCase):
    def test_simple(self):
        self.assertEqual(slugify("Hello"), "hello")

    def test_punctuation_becomes_one_dash(self):
        self.assertEqual(slugify("Hello, World!"), "hello-world")

    def test_runs_of_separators_collapse(self):
        self.assertEqual(slugify("  a -- b  "), "a-b")

    def test_digits_are_kept(self):
        self.assertEqual(slugify("Top 10 tips"), "top-10-tips")


if __name__ == "__main__":
    unittest.main()
