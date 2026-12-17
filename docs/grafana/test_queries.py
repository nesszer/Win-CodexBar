"""复现 Grafana 多选变量的转义行为，校验最终 PromQL 字符串而非预先补转义。"""

import json
from pathlib import Path
import re
import unittest


def expand_variable(values, formatter):
    # 通用 :regex 只处理正则层；Prometheus 默认格式还处理 PromQL 字符串层。
    patterns = [re.sub(r"[\\$^*{}\[\]+?.()|]", lambda match: "\\" + match[0], value)
                for value in values]
    pattern = patterns[0] if len(patterns) == 1 else "(" + "|".join(patterns) + ")"
    if formatter == "regex":
        return pattern
    return pattern.replace("\\", "\\\\").replace('"', '\\"')


def expand_query(query, variables, window):
    query = query.replace("${window:raw}", window)
    return re.sub(
        r"\$\{(job|instance)(?::(regex))?\}",
        lambda match: expand_variable(variables[match[1]], match[2]),
        query,
    )


def queries(document):
    if isinstance(document, dict):
        for key, value in document.items():
            if key in ("expr", "definition", "query") and isinstance(value, str) and "${" in value:
                yield value
            else:
                yield from queries(value)
    elif isinstance(document, list):
        for value in document:
            yield from queries(value)


class DashboardQueriesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dashboards = {
            language: json.loads(Path(__file__).with_name(f"codexbar-codex-{language}.json").read_text(encoding="utf-8"))
            for language in ("zh", "en")
        }
        cls.dashboard = cls.dashboards["zh"]

    def test_query_literals_for_single_multiple_and_all_nodes(self):
        nodes = ["192.168.13.111:8081", "192.168.13.184:8081", "192.168.13.241:8081"]
        for window in ("weekly", "session", "monthly", "code_review"):
            for jobs in (["codex-bar"], ["codex.bar", "codex-other"]):
                for selected in (nodes[:1], nodes[:2], nodes):
                    for query in (query for dashboard in self.dashboards.values() for query in queries(dashboard)):
                        with self.subTest(window=window, jobs=jobs, nodes=selected, query=query):
                            expanded = expand_query(query, {"job": jobs, "instance": selected}, window)
                            self.assertNotIn("${", expanded)
                            # 此处 IP 与正则的转义在 JSON 和 PromQL 双引号字符串中具有相同语法。
                            for operator, literal in re.findall(r'(=~|!~|!=|=)\s*("(?:\\.|[^"\\])*")', expanded):
                                pattern = json.loads(literal)
                                if operator in ("=~", "!~"):
                                    re.compile(pattern)

    def test_default_interpolation_matches_literal_ips(self):
        expanded = expand_query(
            self.dashboard["panels"][0]["targets"][0]["expr"],
            {"job": ["codex-bar"], "instance": ["192.168.13.111:8081", "192.168.13.241:8081"]},
            "weekly",
        )
        literal = re.search(r'instance=~("(?:\\.|[^"\\])*")', expanded)[1]
        pattern = json.loads(literal)
        self.assertIsNotNone(re.fullmatch(pattern, "192.168.13.111:8081"))
        self.assertIsNotNone(re.fullmatch(pattern, "192.168.13.241:8081"))
        self.assertIsNone(re.fullmatch(pattern, "192a168b13c111:8081"))

    def test_explicit_regex_formatter_reproduces_reported_failure(self):
        expanded = expand_query(
            'up{instance=~"${instance:regex}"}',
            {"instance": ["192.168.13.111:8081"]},
            "weekly",
        )
        with self.assertRaises(json.JSONDecodeError):
            json.loads(expanded[len('up{instance=~'):-1])

    def test_subscription_table_only_shows_node_and_end(self):
        # 单查询直接整理节点和结束时间，不再连接开始时间或保留其列映射。
        panel = next(panel for panel in self.dashboard["panels"] if panel.get("title") == "Codex 订阅信息")
        self.assertEqual([target["refId"] for target in panel["targets"]], ["A"])
        end_query = panel["targets"][0]["expr"]
        self.assertLess(end_query.index("codexbar_subscription_expiry_timestamp_seconds"),
                        end_query.index("codexbar_subscription_renewal_timestamp_seconds"))
        self.assertLess(end_query.index("codexbar_subscription_renewal_timestamp_seconds"),
                        end_query.index("codexbar_subscription_period_end_timestamp_seconds"))
        self.assertIn("or on(job, instance)", end_query)
        self.assertNotIn("dates_from_id_token", end_query)
        self.assertEqual([step["id"] for step in panel["transformations"]], ["organize"])
        names = panel["transformations"][0]["options"]["renameByName"]
        self.assertEqual(names, {"node": "节点", "Value": "订阅结束时间"})
        self.assertNotIn("订阅开始时间", json.dumps(panel, ensure_ascii=False))
        self.assertNotIn("codexbar_subscription_start_timestamp_seconds", end_query)
        self.assertIn("登录记录可能滞后", panel["description"])

    def test_node_tables_keep_jobs_sharing_an_instance_apart(self):
        # 两个 job 共用同一 instance 时不能合并成一行：按 (job, instance) 聚合和匹配。
        for language, dashboard in self.dashboards.items():
            for panel in (panel for panel in dashboard["panels"] if panel["id"] in (17, 19)):
                for target in panel["targets"]:
                    with self.subTest(language=language, panel=panel["id"], ref=target["refId"]):
                        expr = target["expr"]
                        self.assertTrue(expr.startswith("label_join("))
                        self.assertTrue(expr.endswith(', "node", " / ", "job", "instance")'))
                        self.assertNotRegex(expr, r"by \(instance\)|on\(instance\)")
                        self.assertIn("by (job, instance)", expr)
                for step in panel["transformations"]:
                    options = step["options"]
                    if step["id"] == "joinByField":
                        self.assertEqual(options["byField"], "node")
                    if step["id"] == "organize":
                        self.assertTrue(options["excludeByName"]["instance"])
                        self.assertIn("node", options["renameByName"])


class EnglishDashboardTest(unittest.TestCase):
    def test_english_variant_preserves_dashboard_behavior(self):
        # 翻译只能改变展示文本；查询、布局、默认值和字段引用必须保持对应。
        directory = Path(__file__).parent
        english_path = directory / "codexbar-codex-en.json"
        self.assertTrue(english_path.is_file(), "缺少可导入的英文面板")
        english = json.loads(english_path.read_text(encoding="utf-8"))
        chinese = json.loads((directory / "codexbar-codex-zh.json").read_text(encoding="utf-8"))
        self.assertFalse(re.search(r"[\u3400-\u9fff]", json.dumps(english, ensure_ascii=False)))
        self.assertNotEqual(english["title"], chinese["title"])
        self.assertIsNone(english["id"])
        self.assertIsNone(english.get("uid"))
        self.assertEqual(english["templating"]["list"][3]["current"]["value"], "weekly")
        for source, translated in zip(chinese["panels"], english["panels"], strict=True):
            self.assertEqual(source["id"], translated["id"])
            self.assertEqual(source["gridPos"], translated["gridPos"])
        subscription = next(panel for panel in english["panels"] if panel["id"] == 19)
        self.assertEqual(subscription["title"], "Codex Subscription")
        self.assertEqual(subscription["transformations"][0]["options"]["renameByName"],
                         {"node": "Node", "Value": "Subscription end"})
        self.assertEqual(subscription["fieldConfig"]["overrides"][0]["matcher"]["options"],
                         "Subscription end")
        self.assertEqual(subscription["targets"],
                         [{**target, "legendFormat": "Subscription end"}
                          for target in next(panel for panel in chinese["panels"]
                                             if panel["id"] == 19)["targets"]])

    def test_queries_and_field_references_stay_equivalent(self):
        directory = Path(__file__).parent
        english = json.loads((directory / "codexbar-codex-en.json").read_text(encoding="utf-8"))
        chinese = json.loads((directory / "codexbar-codex-zh.json").read_text(encoding="utf-8"))
        # 展示文本可以翻译；PromQL 中只有 label_replace 的展示标签值可以变化。
        labels = {"Schema version": "数据结构版本", "Metrics generated at": "指标生成时间",
                  "Metrics stale threshold": "指标过期阈值", "Collection status": "采集状态",
                  "Data age": "数据年龄", "Data updated at": "数据更新时间"}
        for original, translated in zip(queries(chinese), queries(english), strict=True):
            for english_label, chinese_label in labels.items():
                translated = translated.replace(f'"{english_label}"', f'"{chinese_label}"')
            self.assertEqual(original, translated)

        def panels(items):
            for panel in items:
                yield panel
                yield from panels(panel.get("panels", []))

        for source, panel in zip(panels(chinese["panels"]), panels(english["panels"]), strict=True):
            self.assertEqual(source["gridPos"], panel["gridPos"])
            self.assertEqual(source.get("collapsed"), panel.get("collapsed"))
            self.assertEqual(source.get("type"), panel.get("type"))
            self.assertEqual(source.get("datasource"), panel.get("datasource"))
            renames = {}
            for step in panel.get("transformations", []):
                renames.update(step.get("options", {}).get("renameByName", {}))
            for override in panel.get("fieldConfig", {}).get("overrides", []):
                matcher = override["matcher"]
                if matcher["id"] == "byName":
                    self.assertIn(matcher["options"], renames.values())


if __name__ == "__main__":
    unittest.main()
