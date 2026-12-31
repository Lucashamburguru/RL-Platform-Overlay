import json
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import Mock, patch

from check_crate_age import CRATES_IO, SECURITY_PATCHES, check_packages, check_record, index_path


class CooldownTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.index = Path(temp.name)
        self.cache = self.index / "index.crates.io-test/.cache"
        self.now = datetime(2026, 12, 30, 12, tzinfo=timezone.utc)
        self.package = dict(name="example", version="1.0.0", checksum="abc", source=CRATES_IO)
        self.record = dict(name="example", vers="1.0.0", cksum="abc", pubtime="2026-12-23T12:00:00Z")
        self.fetch = Mock()

    def write_cache(self):
        path = self.cache / "ex/am/example"
        path.parent.mkdir(parents=True, exist_ok=True)
        fields = [b"etag", b"0.9.0", b"{}", b"1.0.0", json.dumps(self.record).encode(), b""]
        path.write_bytes(b"\x03\x02\0" + b"\0".join(fields))

    def check(self):
        return check_packages([self.package], self.index, self.now, self.fetch)

    def test_exact_cutoff_and_one_second_early(self):
        self.write_cache()
        self.assertEqual(self.check(), [])
        self.now -= timedelta(seconds=1)
        self.assertIn("eligible 2026-12-30T12:00:00+00:00", self.check()[0])
        self.fetch.assert_not_called()

    def test_only_reviewed_release_and_archives_can_skip_age(self):
        for (name, version), checksum in SECURITY_PATCHES.items():
            package = dict(name=name, version=version, checksum=checksum)
            record = dict(name=name, vers=version, cksum=checksum, pubtime="2026-12-29T11:10:00Z")
            with patch("builtins.print"):
                self.assertIsNone(check_record(package, record, self.now, "0.1.71"))
            self.assertTrue(check_record(package, record, self.now, "0.1.72"))
            for overrides in ({"yanked": True}, {"pubtime": None}, {"pubtime": "2027-01-01T00:00:00Z"}):
                self.assertTrue(check_record(package, record | overrides, self.now, "0.1.71"))
            for field, index_field in (("checksum", "cksum"), ("version", "vers"), ("name", "name")):
                self.assertTrue(check_record(package | {field: "other"}, record | {index_field: "other"},
                                             self.now, "0.1.71"))

    def test_missing_cache_fetched_once(self):
        self.fetch.side_effect = self.write_cache
        self.assertEqual(self.check(), [])
        self.fetch.assert_called_once()

    def test_missing_version_fails_closed(self):
        self.write_cache()
        self.package["version"] = "1.0.1"
        self.assertIn("missing", self.check()[0])
        self.fetch.assert_called_once()

    def test_invalid_metadata_and_other_sources_block(self):
        for field, value in [("cksum", "changed"), ("pubtime", None),
                             ("pubtime", "invalid"), ("pubtime", "2020-01-01")]:
            with self.subTest(field=field, value=value):
                original = self.record[field]
                self.record[field] = value
                self.write_cache()
                self.assertTrue(self.check())
                self.record[field] = original
        self.package["source"] = "git+https://example.org/dependency"
        self.assertIn("unsupported", self.check()[0])

    def test_sparse_index_paths(self):
        for name, path in [("A", "1/a"), ("ab", "2/ab"), ("abc", "3/a/abc"),
                           ("AbCd", "ab/cd/abcd")]:
            self.assertEqual(index_path(name), Path(path))
