# SPDX-License-Identifier: AGPL-3.0-or-later
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import call, patch

directory = Path(__file__).parent
spec = importlib.util.spec_from_file_location("fetch", directory / "fetch-public-faces.py")
fetch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fetch)


class Sources(unittest.TestCase):
    def setUp(self):
        def reject_network(*args, **kwargs):
            self.fail("Unexpected network request")

        guard = patch.object(fetch.urllib.request, "urlopen", side_effect=reject_network)
        request = guard.start()
        self.addCleanup(guard.stop)
        self.addCleanup(request.assert_not_called)

    def test_own(self):
        person = "Test_Person"
        for category in ["Photographs_by_Test_Person", "Videos_by_Test_Person",
                         "Test_Person_with_Other_Person"]:
            self.assertFalse(fetch.own(category, person), category)
        for category in ["Test_Person_by_year", "Test_Person_in_2015"]:
            self.assertTrue(fetch.own(category, person), category)

    def test_candidates(self):
        photos = "Photographs_by_Test_Person"
        categories = {
            "Test_Person": (["File:a.jpg"], [photos, "Test_Person_by_year"]),
            "Test_Person_by_year": ([], ["Test_Person_in_2015"]),
            "Test_Person_in_2015": (["File:b.jpg"], []),
            photos: (["File:earth.jpg"], []),
        }
        with patch.object(fetch, "members", side_effect=categories.__getitem__) as members:
            titles, _ = fetch.candidates("Test_Person", ["Test_Person"], 10)
        self.assertEqual(titles, ["File:a.jpg", "File:b.jpg"])
        self.assertNotIn(call(photos), members.call_args_list)

    def test_people(self):
        lines = (directory / "people.txt").read_text().splitlines()
        self.assertIn("schumer Charles_Schumer Charles_Schumer", lines)
        self.assertIn("skelly Scott_J._Kelly Scott_J._Kelly", lines)
        for obsolete in ["Chuck_Schumer", "Scott_Kelly_(astronaut)"]:
            self.assertFalse(any(obsolete in line for line in lines))


if __name__ == "__main__":
    unittest.main()
