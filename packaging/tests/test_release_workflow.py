import hashlib
import io
import json
import os
import pathlib
import plistlib
import runpy
import subprocess
import tarfile
import tempfile
import unittest

import yaml


class ReleaseWorkflowTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        root = pathlib.Path(__file__).resolve().parents[2]
        cls.root = root
        script = runpy.run_path(str(root / "packaging/sign-update.py"))
        cls.describe_asset = staticmethod(script["describe_asset"])
        cls.workflow = yaml.load(
            (root / ".github/workflows/build-packages.yml").read_text(),
            Loader=yaml.BaseLoader,
        )

    def test_macos_manifest_hashes_the_bundle_archive_and_its_executable(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = pathlib.Path(temporary) / "deshcmd-macos-aarch64-app.tar.gz"
            for entries in [
                {
                    "DeshCmd.app/Contents/MacOS/deshcmd": b"Mach-O fixture",
                    "DeshCmd.app/Contents/Info.plist": b"plist fixture",
                },
                {"deshcmd": b"Mach-O fixture"},
            ]:
                with tarfile.open(path, "w:gz") as archive:
                    for name, data in entries.items():
                        entry = tarfile.TarInfo(name)
                        entry.size = len(data)
                        archive.addfile(entry, io.BytesIO(data))
                if "deshcmd" in entries:
                    with self.assertRaises(ValueError):
                        self.describe_asset(path)
                else:
                    asset = self.describe_asset(path)
                    self.assertEqual(asset["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())
                    self.assertEqual(
                        asset["executable_sha256"],
                        hashlib.sha256(b"Mach-O fixture").hexdigest(),
                    )

    def test_macos_bundle_and_update_archive_include_the_finder_icon(self):
        step = next(
            step for step in self.workflow["jobs"]["package"]["steps"]
            if step.get("name") == "Build and package macOS app"
        )
        with tempfile.TemporaryDirectory() as temporary:
            work = pathlib.Path(temporary)
            target = work / "target/aarch64-apple-darwin/release"
            target.mkdir(parents=True)
            (target / "deshcmd").write_bytes(b"Mach-O fixture")
            (work / "dist").mkdir()
            (work / "packaging").symlink_to(self.root / "packaging", target_is_directory=True)
            (work / "LICENSE").symlink_to(self.root / "LICENSE")
            for command in ("cargo", "codesign", "hdiutil", "plutil"):
                stub = work / command
                stub.write_text("#!/bin/sh\nexit 0\n")
                stub.chmod(0o755)
            env = dict(
                os.environ, PATH=f"{work}:{os.environ['PATH']}", VERSION="0.1.6",
                ARCH="aarch64", TARGET="aarch64-apple-darwin", RUNNER_TEMP=temporary,
                BUILD_STANDALONE="true", PACKAGE="dist/deshcmd-0.1.6-aarch64.dmg",
                GITHUB_ENV=str(work / "github-env"), TMPDIR=temporary,
            )
            subprocess.run(
                ["bash", "-eo", "pipefail", "-c", step["run"]],
                env=env, cwd=work, check=True,
            )
            contents = work / "deshcmd-dmg/DeshCmd.app/Contents"
            plist = plistlib.loads((contents / "Info.plist").read_bytes())
            icon_path = pathlib.Path("Resources") / plist["CFBundleIconFile"]
            icon = (contents / icon_path).read_bytes()
            self.assertTrue(icon.startswith(b"icns"))
            with tarfile.open(work / "dist/deshcmd-macos-aarch64-app.tar.gz") as archive:
                self.assertEqual(archive.extractfile(f"DeshCmd.app/Contents/{icon_path}").read(), icon)

    def test_only_promotes_after_signed_assets_are_uploaded(self):
        self.assertEqual(set(self.workflow["on"]), {"workflow_dispatch"})
        attach = self.workflow["jobs"]["attach"]
        self.assertIn("prepare", attach["needs"])
        steps = attach["steps"]
        signed_upload = next(
            index for index, step in enumerate(steps)
            if "dist/latest.json dist/latest.json.sig" in step.get("run", "")
        )
        promotion = next(
            index for index, step in enumerate(steps)
            if "--draft=false" in step.get("run", "")
        )
        self.assertLess(signed_upload, promotion)
        self.assertEqual(steps[signed_upload]["if"], "needs.prepare.outputs.signed == 'true'")
        self.assertNotIn("continue-on-error", steps[signed_upload])
        self.assertNotIn("if", steps[promotion])
        self.assertEqual(steps[promotion]["env"]["PROMOTE"], "${{ needs.prepare.outputs.signed }}")
        self.assertIn(' --latest="$PROMOTE" ', steps[promotion]["run"])

    def test_checks_draft_and_signing_status(self):
        preflight = next(
            step["run"] for step in self.workflow["jobs"]["prepare"]["steps"]
            if step.get("id") == "draft"
        )
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            gh = root / "gh"
            gh.write_text('#!/bin/sh\nprintf "%s\\n" "$RELEASE_JSON"\n')
            gh.chmod(0o700)
            output = root / "output"
            for draft, prerelease, key, signed in [
                (False, False, "key", None),
                (True, True, "key", "false"),
                (True, False, "", "false"),
                (True, False, "key", "true"),
            ]:
                with self.subTest(draft=draft, prerelease=prerelease, key=key):
                    output.write_text("")
                    env = dict(
                        os.environ,
                        PATH=f"{root}:{os.environ['PATH']}",
                        GITHUB_REPOSITORY="test/deshcmd",
                        RELEASE_TAG="v0.1.1",
                        UPDATE_PUBLIC_KEY=key,
                        RELEASE_JSON=json.dumps({"isDraft": draft, "isPrerelease": prerelease}),
                        GITHUB_OUTPUT=str(output),
                    )
                    result = subprocess.run(
                        ["bash", "-eo", "pipefail", "-c", preflight],
                        env=env, capture_output=True, text=True,
                    )
                    if signed is None:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn("Release must be a draft", result.stderr)
                        self.assertEqual(output.read_text(), "")
                    else:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertEqual(output.read_text(), f"signed={signed}\n")

    def test_draft_lookup_has_write_access_without_granting_it_to_builds(self):
        jobs = self.workflow["jobs"]
        prepare_permissions = jobs["prepare"].get("permissions", self.workflow["permissions"])
        self.assertEqual(prepare_permissions["contents"], "write")
        package_permissions = jobs["package"].get("permissions", self.workflow["permissions"])
        self.assertEqual(package_permissions["contents"], "read")
