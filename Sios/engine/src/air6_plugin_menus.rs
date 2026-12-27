use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub(crate) fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && segment.as_bytes()[0].is_ascii_alphanumeric()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".+_-".contains(&byte))
}

pub(crate) fn valid_path(path: &str) -> bool {
    path.starts_with("admin/")
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment.len() <= 128
                && !matches!(segment, "." | "..")
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".+_-~".contains(&byte))
        })
}

#[derive(Default)]
pub(crate) struct PackageMenus<'a> {
    files: HashSet<&'a str>,
    declared: HashSet<String>,
}

impl<'a> PackageMenus<'a> {
    pub(crate) fn from_manifest(manifest: &'a str) -> Self {
        let files = manifest
            .lines()
            .map(|line| line.trim_start_matches('/'))
            .collect();
        let mut result = Self {
            files,
            declared: HashSet::new(),
        };
        for file in manifest.lines().map(|line| line.trim_start_matches('/')) {
            let Some(name) = file.strip_prefix("usr/share/luci/menu.d/") else {
                continue;
            };
            if !valid_segment(name) || !name.ends_with(".json") {
                continue;
            }
            let path = Path::new("/usr/share/luci/menu.d").join(name);
            if let Ok(contents) = fs::read_to_string(path) {
                result.register_json(&contents);
            }
        }
        result
    }

    fn register_json(&mut self, contents: &str) {
        if let Ok(Value::Object(nodes)) = serde_json::from_str(contents) {
            self.declared.extend(
                nodes
                    .into_iter()
                    .map(|(path, _)| path)
                    .filter(|path| valid_path(path)),
            );
        }
    }

    pub(crate) fn has_frontend(&self) -> bool {
        self.files.iter().any(|file| {
            file.starts_with("usr/share/luci/menu.d/")
                || file.starts_with("usr/lib/lua/luci/controller/")
        })
    }

    fn owns(&self, path: &str, action: &Value) -> bool {
        if self.declared.contains(path) {
            return true;
        }
        let resource = action["path"].as_str().unwrap_or("");
        match action["type"].as_str() {
            Some("view") => self
                .files
                .contains(format!("www/luci-static/resources/view/{resource}.js").as_str()),
            Some("template") => {
                self.files
                    .contains(format!("usr/lib/lua/luci/view/{resource}.htm").as_str())
                    || self
                        .files
                        .contains(format!("usr/share/ucode/luci/template/{resource}.ut").as_str())
            }
            Some("call" | "function") => {
                let module = action["module"].as_str().unwrap_or("");
                let function = action["function"].as_str().unwrap_or("");
                if module == "luci.dispatcher"
                    && matches!(function, "invoke_cbi_action" | "invoke_form_action")
                {
                    let model = action["parameters"][0].as_str().unwrap_or("");
                    return self
                        .files
                        .contains(format!("usr/lib/lua/luci/model/cbi/{model}.lua").as_str());
                }
                let module_path = module.replace('.', "/");
                self.files
                    .contains(format!("usr/lib/lua/{module_path}.lua").as_str())
                    || self
                        .files
                        .contains(format!("usr/share/ucode/{module_path}.uc").as_str())
            }
            _ => false,
        }
    }
}

struct MenuNode<'a> {
    path: String,
    title: Option<&'a str>,
    data: &'a Value,
}

impl MenuNode<'_> {
    fn order(&self) -> i64 {
        self.data["order"].as_i64().unwrap_or(1000)
    }

    fn action(&self) -> &Value {
        &self.data["action"]
    }

    fn is_page(&self) -> bool {
        matches!(
            self.action()["type"].as_str(),
            Some("view" | "template" | "call" | "function")
        )
    }
}

/// Walk the dispatcher menu after it has applied dependencies and session ACLs.
/// Untitled routes back forms and RPC requests, but don't belong in navigation.
fn collect_available<'a>(tree: &'a Value, parent: &str, nodes: &mut Vec<MenuNode<'a>>) {
    let Some(children) = tree["children"].as_object() else {
        return;
    };
    for (name, child) in children {
        if !valid_segment(name) || child["satisfied"] == false {
            continue;
        }
        let path = format!("{parent}/{name}");
        if valid_path(path.trim_start_matches('/')) {
            let title = child["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty());
            nodes.push(MenuNode {
                path: path[1..].to_owned(),
                title,
                data: child,
            });
        }
        collect_available(child, &path, nodes);
    }
}

pub(crate) struct MenuTree<'a> {
    nodes: Vec<MenuNode<'a>>,
}

impl<'a> MenuTree<'a> {
    pub(crate) fn new(tree: &'a Value) -> Self {
        let mut nodes = Vec::new();
        collect_available(&tree["children"]["admin"], "/admin", &mut nodes);
        Self { nodes }
    }

    fn resolve(
        &'a self,
        node: &'a MenuNode<'a>,
        visited: &mut HashSet<&'a str>,
    ) -> Option<&'a MenuNode<'a>> {
        if !visited.insert(node.path.as_str()) {
            return None;
        }
        if node.is_page() {
            return Some(node);
        }
        match node.action()["type"].as_str() {
            Some("alias" | "rewrite") => {
                let path = node.action()["path"].as_str()?.trim_matches('/');
                let destination = self.nodes.iter().find(|entry| entry.path == path)?;
                self.resolve(destination, visited)
            }
            Some("firstchild") => {
                let mut children: Vec<_> = self
                    .nodes
                    .iter()
                    .filter(|entry| {
                        entry.title.is_some()
                            && entry.data["firstchild_ineligible"] != true
                            && entry
                                .path
                                .rsplit_once('/')
                                .is_some_and(|(parent, _)| parent == node.path)
                    })
                    .collect();
                children
                    .sort_by(|a, b| a.order().cmp(&b.order()).then_with(|| a.path.cmp(&b.path)));
                children
                    .into_iter()
                    .find_map(|child| self.resolve(child, visited))
            }
            _ => None,
        }
    }

    pub(crate) fn plugin(&'a self, package: &PackageMenus<'_>) -> PluginNavigation<'a> {
        let mut entries = Vec::new();
        let mut home = None;
        for node in &self.nodes {
            if node.title.is_none() {
                continue;
            }
            let Some(destination) = self.resolve(node, &mut HashSet::new()) else {
                continue;
            };
            let direct = package.owns(&node.path, node.action());
            let under_group = destination
                .path
                .strip_prefix(&node.path)
                .is_some_and(|rest| rest.starts_with('/'));
            let plugin_group = node.path.split('/').count() >= 3
                && under_group
                && package.owns(&destination.path, destination.action());
            if !direct && !plugin_group {
                continue;
            }
            entries.push((
                destination,
                destination.title.or(node.title).unwrap_or_default(),
            ));
            let rank = |entry: &MenuNode<'_>| (entry.path.split('/').count(), entry.order());
            if home.is_none_or(|(current, _)| rank(node) < rank(current)) {
                home = Some((node, destination));
            }
        }
        entries
            .sort_by(|(a, _), (b, _)| a.order().cmp(&b.order()).then_with(|| a.path.cmp(&b.path)));
        entries.dedup_by(|(a, _), (b, _)| a.path == b.path);
        PluginNavigation {
            title: home.and_then(|(node, _)| node.title),
            landing: home.map(|(_, destination)| destination.path.as_str()),
            entries: entries
                .into_iter()
                .map(|(node, title)| MenuEntry {
                    path: &node.path,
                    title,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct PluginNavigation<'a> {
    pub(crate) title: Option<&'a str>,
    pub(crate) landing: Option<&'a str>,
    pub(crate) entries: Vec<MenuEntry<'a>>,
}

#[derive(Serialize)]
pub(crate) struct MenuEntry<'a> {
    path: &'a str,
    title: &'a str,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn admin_tree(children: Value) -> Value {
        json!({"children":{"admin":{"children":{"services":{"title":"Services","children":children}}}}})
    }

    #[test]
    fn legacy_plugin_opens_its_alias_and_lists_only_visible_controls() {
        let data = admin_tree(json!({
            "custom": {
                "title":"Custom",
                "action":{"type":"alias","path":"admin/services/custom/overview"},
                "children":{
                    "overview":{"title":"Overview","order":40,"action":{"type":"call","module":"luci.dispatcher","function":"invoke_form_action","parameters":["example/main"]}},
                    "settings":{"title":"Settings","order":20,"action":{"type":"call","module":"luci.dispatcher","function":"invoke_cbi_action","parameters":["example/config"]}},
                    "status":{"action":{"type":"call","module":"luci.controller.example","function":"status"}},
                    "hidden":{"title":"Restricted","satisfied":false,"action":{"type":"call","module":"luci.controller.example","function":"private_page"}}
                }
            }
        }));
        let package = PackageMenus::from_manifest(
            "/usr/lib/lua/luci/controller/example.lua\n/usr/lib/lua/luci/model/cbi/example/main.lua\n/usr/lib/lua/luci/model/cbi/example/config.lua",
        );
        let tree = MenuTree::new(&data);
        let navigation = tree.plugin(&package);
        assert_eq!(navigation.title, Some("Custom"));
        assert_eq!(navigation.landing, Some("admin/services/custom/overview"));
        assert_eq!(
            navigation
                .entries
                .iter()
                .map(|entry| entry.title)
                .collect::<Vec<_>>(),
            ["Settings", "Overview"]
        );
    }

    #[test]
    fn declared_groups_resolve_first_eligible_child_with_dispatcher_order() {
        let data = admin_tree(json!({
            "controls": {
                "title":"Controls",
                "action":{"type":"firstchild"},
                "children":{
                    "tools":{"title":"Tools","order":30,"action":{"type":"view","path":"shared/tools"}},
                    "overview":{"title":"Overview","order":10,"action":{"type":"view","path":"shared/overview"}},
                    "extra":{"title":"Extra","order":1,"firstchild_ineligible":true,"action":{"type":"view","path":"shared/extra"}},
                    "missing":{"title":"Missing","order":0,"satisfied":false,"action":{"type":"view","path":"shared/missing"}}
                }
            },
            "unrelated":{"title":"Unrelated","action":{"type":"template","path":"another/app"}}
        }));
        let mut package = PackageMenus::default();
        package
            .register_json(r#"{"admin/services/controls":{},"admin/services/controls/tools":{}}"#);
        let tree = MenuTree::new(&data);
        let navigation = tree.plugin(&package);
        assert_eq!(navigation.title, Some("Controls"));
        assert_eq!(navigation.landing, Some("admin/services/controls/overview"));
        assert_eq!(
            navigation
                .entries
                .iter()
                .map(|entry| entry.title)
                .collect::<Vec<_>>(),
            ["Overview", "Tools"]
        );
    }

    #[test]
    fn visible_alias_can_open_an_unlabelled_view_without_showing_private_actions() {
        let data = admin_tree(json!({
            "root":{"title":"Plugin","action":{"type":"alias","path":"admin/services/root/overview"},
                "children":{
                    "overview":{"action":{"type":"view","path":"shared/overview"}},
                    "status":{"action":{"type":"call","module":"luci.controller.example","function":"status"}}
                }},
            "loop":{"title":"Loop","action":{"type":"alias","path":"admin/services/loop"}}
        }));
        let mut package = PackageMenus::from_manifest("/usr/lib/lua/luci/controller/example.lua");
        package.register_json(r#"{"admin/services/root":{},"admin/services/loop":{}}"#);
        let tree = MenuTree::new(&data);
        let navigation = tree.plugin(&package);
        assert_eq!(navigation.landing, Some("admin/services/root/overview"));
        assert_eq!(navigation.entries.len(), 1);
        assert_eq!(navigation.entries[0].title, "Plugin");
        assert!(!valid_path("admin/../services"));
        assert!(!valid_segment("--allow-untrusted"));
    }
}
