"""Regression tests for OpenCode event accounting and provider outcomes."""

import json
import unittest

from opencode_provider import parse_events


def events(*records):
    return "\n".join(json.dumps({"sessionID": "ses_fixture", **row}) for row in records)


class OpenCodeEvents(unittest.TestCase):
    def test_success_and_observable_usage(self):
        result = parse_events(events(
            {"type": "text", "part": {"text": "return 4;"}},
            {"type": "step_finish", "part": {"tokens": {"input": 11, "output": 4}, "cost": 0}},
        ), status=0)
        self.assertTrue(result["ok"])
        self.assertEqual(result["session_id"], "ses_fixture")
        self.assertEqual(result["text"], "return 4;")
        self.assertEqual(result["usage"], [{"tokens": {"input": 11, "output": 4}, "cost": 0}])

    def test_quota_failure_overrides_process_status_and_omits_headers(self):
        result = parse_events(events(
            {"type": "step_start"},
            {"type": "error", "error": {"status": 429, "retryAfterMs": 12345,
                                      "response": {"headers": {"authorization": "example"}}}},
        ), status=0)
        self.assertFalse(result["ok"])
        self.assertEqual(result["failure"], "rate_limit")
        self.assertEqual(result["provider_error"]["retryAfterMs"], 12345)
        self.assertNotIn("authorization", str(result))

    def test_completed_empty_answer_is_a_model_outcome(self):
        result = parse_events(events(
            {"type": "step_start"},
            {"type": "step_finish", "part": {"reason": "stop", "tokens": {"output": 1}}},
        ), status=0)
        self.assertTrue(result["ok"])
        self.assertEqual(result["text"], "")

    def test_malformed_incomplete_or_tool_output_is_not_a_solution(self):
        wire = events({"type": "text", "part": {"text": "unused"}})
        for result in (
            parse_events(wire + "\n{", status=0),
            parse_events(wire, status=-9, timed_out=True),
            parse_events(wire + "\n" + events({"type": "tool_use"}), status=0),
        ):
            self.assertFalse(result["ok"])
