#!/usr/bin/env python3
"""Unit tests for the once-per-session rules hook (KAIROS-T-0498,
COLLIERY-I-0631): on the first Kairos tool call of a session it gives the
Kairos rules as additional context, once. Stdlib only; run with
`python3 -m unittest plugin/hooks/test_kairos_rules.py` (or `angreal test
unit`, which includes it).

The tests run `kairos_rules.py` as a subprocess, the way Claude Code runs
it, with KAIROS_RULES_STATE_DIR and CLAUDE_PROJECT_DIR pointing at a
temporary directory. No test calls a server."""

import os as _os  # noqa: E402
import sys as _sys  # noqa: E402

_sys.path.insert(0, _os.path.dirname(_os.path.abspath(__file__)))
import hook_test_env  # noqa: E402,F401  (KAIROS-T-0712: no live env, a temp HOME)


import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "kairos_rules.py")
SPEC = importlib.util.spec_from_file_location("kairos_rules", SCRIPT)
kairos_rules = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(kairos_rules)

SESSION = "session-0001"
URL = "https://kairos.example.com"

WIRING = {
    "tenant": "acme",
    "repository": "payments-api",
    "team_board": "platform-delivery",
    "adr_board": "platform-adrs",
}


def payload(tool_name, tool_input=None, session=SESSION):
    return json.dumps(
        {"session_id": session, "tool_name": tool_name, "tool_input": tool_input or {}}
    )


class KairosRulesCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.project = os.path.join(self.tmp.name, "project")
        os.makedirs(os.path.join(self.project, ".claude"))
        self.state_dir = os.path.join(self.tmp.name, "rules")
        # A stub `kairos` gives the binding (KAIROS-T-0742: no file is read).
        hook_test_env.stub_kairos(os.path.join(self.tmp.name, "bin"))
        self.binding = os.path.join(self.tmp.name, "binding.json")
        self.env = dict(
            os.environ,
            KAIROS_RULES_STATE_DIR=self.state_dir,
            CLAUDE_PROJECT_DIR=self.project,
            PATH=os.path.join(self.tmp.name, "bin") + os.pathsep + "/usr/bin:/bin",
            STUB_BINDING=self.binding,
        )

    def tearDown(self):
        self.tmp.cleanup()

    def wire(self, url=URL):
        hook_test_env.write_binding(self.binding, dict(WIRING, deployment_url=url))

    def run_hook(self, stdin, env=None):
        return subprocess.run(
            [sys.executable, SCRIPT],
            input=stdin,
            capture_output=True,
            text=True,
            env=env or self.env,
            cwd=self.tmp.name,
            check=False,
        )

    def context(self, result):
        self.assertEqual(result.returncode, 0, result.stderr)
        if not result.stdout:
            return None
        output = json.loads(result.stdout)["hookSpecificOutput"]
        self.assertEqual(output["hookEventName"], "PreToolUse")
        self.assertNotIn("permissionDecision", output)
        return output["additionalContext"]


class FiresOnce(KairosRulesCase):
    def test_the_first_kairos_tool_call_gets_the_rules_and_the_second_does_not(self):
        self.wire()
        first = self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item")))
        self.assertIsNotNone(first)
        self.assertIn("Kairos rules", first)
        second = self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__search")))
        self.assertIsNone(second)

    def test_a_different_session_gets_the_rules_again(self):
        self.wire()
        self.context(self.run_hook(payload("mcp__kairos__get_item")))
        other = self.context(self.run_hook(payload("mcp__kairos__get_item", session="session-0002")))
        self.assertIsNotNone(other)

    def test_a_version_bump_fires_again(self):
        self.wire()
        self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item")))
        env = dict(self.env, KAIROS_RULES_VERSION_OVERRIDE=str(kairos_rules.RULES_VERSION + 1))
        again = self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item"), env=env))
        self.assertIsNotNone(again)

    def test_the_marker_is_keyed_by_session_and_version(self):
        self.wire()
        self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item")))
        self.assertTrue(
            os.path.isfile(os.path.join(self.state_dir, f"{SESSION}-{kairos_rules.RULES_VERSION}"))
        )


class WhichToolsFire(KairosRulesCase):
    def test_each_kairos_tool_shape_fires(self):
        shapes = (
            payload("mcp__plugin_kairos_kairos__get_item"),
            payload("mcp__kairos__board_items"),
            payload("mcp__plugin_kairos_kairos-code__code_search"),
            payload("Skill", {"skill": "kairos:implement"}),
            payload("Skill", {"skill": "kairos-vocabulary"}),
            payload("Bash", {"command": "kairos item get ACME-T-0001"}),
            payload("Bash", {"command": "env -u KAIROS_URL kairos --version"}),
            payload("Bash", {"command": "git status && kairos index update"}),
        )
        for index, shape in enumerate(shapes):
            with self.subTest(shape=shape):
                self.wire()
                context = self.context(self.run_hook(shape.replace(SESSION, f"s-{index}")))
                self.assertIsNotNone(context)

    def test_other_tools_do_not_fire(self):
        self.wire()
        shapes = (
            payload("Read", {"file_path": "/x"}),
            payload("mcp__github__get_pr"),
            payload("Skill", {"skill": "tdd"}),
            payload("Bash", {"command": "git status"}),
            payload("Bash", {"command": "echo kairos"}),
            payload("Bash", {"command": "grep kairos README.md"}),
        )
        for shape in shapes:
            with self.subTest(shape=shape):
                result = self.run_hook(shape)
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
        self.assertFalse(os.path.exists(self.state_dir))

    def test_bad_input_gives_no_output_and_exit_0(self):
        for stdin in ("", "not json", "[]", json.dumps({"tool_name": "Skill"})):
            with self.subTest(stdin=stdin):
                result = self.run_hook(stdin)
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")


class TheRulesText(KairosRulesCase):
    def test_with_a_wired_url_every_short_code_is_a_link(self):
        self.wire()
        text = self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item")))
        self.assertIn(f"{URL}/items/COLLIERY-I-0627", text)
        self.assertIn(f"{URL}/items/COLLIERY-I-0628", text)
        self.assertIn(f"`{URL}/items/<CODE>`", text)
        self.assertNotRegex(text, r"(?<![/\w-])COLLIERY-I-06")

    def test_with_no_wiring_the_codes_stay_bare(self):
        text = self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item")))
        self.assertIsNotNone(text)
        self.assertIn("COLLIERY-I-0627", text)
        self.assertNotIn("/items/", text)
        self.assertIn("bare short code", text)

    def test_the_rules_name_each_line_of_the_initiatives(self):
        self.wire()
        text = self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item")))
        for phrase in (
            "Backlog, Todo, Active, Completed",
            "Ground before you plan",
            "ADR",
            # KAIROS-T-0599: the two routes to the ADRs and the documents.
            "`get_repository <slug>`",
            "the ADRs of the owner team",
            "`team_pages <team>`",
            "local memory",
            '"not checked"',
            # KAIROS-T-0759: the code index before a read of a file.
            "Code index first",
            "`code_search`",
            "`kairos index update`",
            # KAIROS-T-0761: mark a notification read after the act.
            "`mark_events_read`",
            "Do not mark a notification read before you have read it.",
        ):
            self.assertIn(phrase, text)
        self.assertNotIn("KAIROS_MCP_KEY", text)
        # The budget of the rules. The writing card has its own (below).
        self.assertLess(len(kairos_rules.build_rules(URL)), 2000)

    def test_the_codes_of_the_rules_are_links_and_the_card_has_none(self):
        text = kairos_rules.build_context(URL)
        rules, card = text.split("\n\n", 1)
        self.assertIn(f"{URL}/items/COLLIERY-I-0627", rules)
        self.assertEqual(card, kairos_rules.card())

    def test_linkify_is_pure(self):
        self.assertEqual(
            kairos_rules.linkify("see ACME-T-0042.", URL), f"see {URL}/items/ACME-T-0042."
        )
        self.assertEqual(kairos_rules.linkify("see ACME-T-0042.", ""), "see ACME-T-0042.")
        already = f"{URL}/items/ACME-T-0042"
        self.assertEqual(kairos_rules.linkify(already, URL), already)


REPO_ROOT = os.path.dirname(os.path.dirname(HERE))
WORD_LIST = os.path.join(REPO_ROOT, "crates", "kairos-plain", "data")


def word_list_rows(name):
    """The rows of a file of the word list: no comment, no header."""
    with open(os.path.join(WORD_LIST, name), encoding="utf-8") as handle:
        lines = [line.rstrip("\n") for line in handle if not line.startswith("#")]
    return [line.split("\t") for line in lines[1:] if line.strip()]


def plain(cell):
    """A "use instead" cell with no part of speech: `one (TN) more` is `one
    more`."""
    import re

    return [
        " ".join(re.sub(r"\([^)]*\)", " ", part).split())
        for part in cell.split(";")
    ]


class TheWritingCard(KairosRulesCase):
    """KAIROS-T-0851: the writing card comes with the Kairos rules."""

    def test_the_card_comes_after_the_rules_with_and_without_a_wiring(self):
        bare = self.context(self.run_hook(payload("mcp__plugin_kairos_kairos__get_item")))
        self.assertIn("Writing rules (from the kairos plugin):", bare)
        self.assertLess(bare.index("Kairos rules ("), bare.index("Writing rules ("))
        self.wire()
        wired = self.context(
            self.run_hook(payload("mcp__plugin_kairos_kairos__get_item", session="session-0002"))
        )
        self.assertTrue(wired.endswith(kairos_rules.card()))

    def test_the_card_has_the_two_levels_in_sequence(self):
        card = kairos_rules.card()
        relaxed = card.index("All text (the relaxed level, not checked):")
        full = card.index("Procedural text (full STE, checked):")
        self.assertLess(relaxed, full)
        for phrase in (
            "One idea in each sentence.",
            "Keep the facts",
            "Code, commands, paths, names and quotes stay exact.",
        ):
            self.assertLess(card.index(phrase), full, phrase)
        for phrase in (
            "an acceptance criterion, an error message, CLI help text",
            "20 words or fewer",
            "Simple present, past and future only.",
            "No contraction, semicolon, dash as punctuation or Latin abbreviation.",
        ):
            self.assertGreater(card.index(phrase), full, phrase)

    def test_the_card_names_the_check_and_the_reference_file(self):
        card = kairos_rules.card()
        self.assertIn("`kairos plain check <file>`", card)
        self.assertIn("`check_text`", card)
        self.assertIn('say "not checked"', card)
        self.assertTrue(card.endswith(kairos_rules.REFERENCE))
        self.assertTrue(os.path.isfile(kairos_rules.REFERENCE), kairos_rules.REFERENCE)
        self.assertTrue(
            kairos_rules.REFERENCE.endswith(
                os.path.join("references", "simplified-technical-english.md")
            )
        )

    def test_the_card_cites_no_item_and_no_deployment(self):
        card = kairos_rules.card()
        self.assertIsNone(kairos_rules.SHORT_CODE.search(card), card)
        self.assertNotIn("http", card)
        self.assertEqual(kairos_rules.linkify(card, URL), card)

    def test_the_card_names_no_term_of_the_kairos_product(self):
        import re

        words = set(re.findall(r"[a-z]+", kairos_rules.card().lower()))
        product = {
            "organization", "tenant", "board", "column", "lane", "strategy",
            "initiative", "task", "adr", "capability", "team", "proposal",
            "issuer", "deployment", "backlog", "todo",
        }
        self.assertEqual(words & product, set())

    def test_the_card_follows_its_own_word_pairs(self):
        """The text of the card, without its list of word pairs, uses no
        word that the list tells the reader not to write."""
        import re

        text = kairos_rules.CARD.format(words="", reference="")
        words = set(re.findall(r"[a-z]+", text.lower()))
        self.assertEqual(words & {word for word, _ in kairos_rules.CARD_WORDS}, set())

    def test_the_card_is_short(self):
        card = kairos_rules.card()
        self.assertLessEqual(len(card.splitlines()), 25)
        self.assertLess(len(card), 2100)

    def test_the_card_has_each_word_pair(self):
        card = kairos_rules.card()
        self.assertEqual(len(kairos_rules.CARD_WORDS), 13)
        for word, instead in kairos_rules.CARD_WORDS:
            self.assertIn(f"not {word}", card)
            for written in instead:
                self.assertIn(written, card)
        self.assertIn("can (not may, not would)", card)
        self.assertIn("each or all (not every)", card)

    def test_each_word_pair_is_in_the_word_list(self):
        """A word of the card is not approved, and each word to write is a
        replacement that the word list gives for it."""
        not_approved = {}
        for row in word_list_rows("not-approved-words.tsv"):
            not_approved.setdefault(row[0].lower(), []).extend(plain(row[2]))
        approved = {row[0].lower() for row in word_list_rows("approved-words.tsv")}
        for word, instead in kairos_rules.CARD_WORDS:
            self.assertIn(word, not_approved, f"{word!r} is not in the not-approved list")
            self.assertNotIn(word, approved, f"{word!r} is in the approved list")
            for written in instead:
                self.assertIn(
                    written,
                    not_approved[word],
                    f"the word list does not give {written!r} for {word!r}: "
                    f"{not_approved[word]}",
                )


class Registered(unittest.TestCase):
    def test_the_hook_is_registered_for_the_kairos_tools_skill_and_bash(self):
        with open(os.path.join(HERE, "hooks.json"), encoding="utf-8") as handle:
            hooks = json.load(handle)
        import re

        entries = [
            entry
            for entry in hooks["hooks"]["PreToolUse"]
            if any("kairos_rules.py" in hook["command"] for hook in entry["hooks"])
        ]
        self.assertEqual(len(entries), 1)
        matcher = re.compile(entries[0]["matcher"])
        for name in ("mcp__plugin_kairos_kairos__get_item", "mcp__kairos__search", "Skill", "Bash"):
            self.assertTrue(matcher.search(name), name)
        self.assertFalse(matcher.search("Read"))


if __name__ == "__main__":
    unittest.main()
