//! Read panel placement from COSMIC's RON files without launching any applets.
use std::{collections::HashMap, fs, path::Path};

#[derive(Default)]
pub struct Placement {
    locations: HashMap<String, Vec<String>>,
    incomplete: bool,
}

impl Placement {
    pub fn read() -> Self {
        match dirs::config_dir() {
            Some(path) => Self::from_dir(&path.join("cosmic")),
            None => Self {
                incomplete: true,
                ..Self::default()
            },
        }
    }

    fn from_dir(root: &Path) -> Self {
        let mut result = Self::default();
        let names = fs::read_to_string(root.join("com.system76.CosmicPanel/v1/entries"))
            .ok()
            .and_then(|s| ron::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_else(|| vec!["Panel".into(), "Dock".into()]);
        let mut found = false;
        for name in names {
            if name.contains('/') {
                continue;
            }
            let dir = root.join(format!("com.system76.CosmicPanel.{name}/v1"));
            for part in ["plugins_center", "plugins_wings"] {
                match fs::read_to_string(dir.join(part)) {
                    Ok(s) => {
                        found = true;
                        result.add(&name, part, &s);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(_) => result.incomplete = true,
                }
            }
        }
        result.incomplete |= !found;
        result
    }

    fn add(&mut self, name: &str, part: &str, contents: &str) {
        let ids = if part == "plugins_center" {
            ron::from_str::<Option<Vec<String>>>(contents).map(Option::unwrap_or_default)
        } else {
            ron::from_str::<Option<(Vec<String>, Vec<String>)>>(contents).map(|pair| {
                let (mut left, right) = pair.unwrap_or_default();
                left.extend(right);
                left
            })
        };
        let Ok(ids) = ids else {
            self.incomplete = true;
            return;
        };
        for id in ids {
            let locations = self.locations.entry(id).or_default();
            if !locations.iter().any(|s| s == name) {
                locations.push(name.to_owned());
            }
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.locations.contains_key(id)
    }

    pub fn label(&self, id: &str) -> String {
        match self.locations.get(id) {
            Some(names) => names.join(" · "),
            None if self.incomplete => "Placement unknown".into(),
            None => "Inactive".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_ids_and_multiple_locations() {
        let mut placement = Placement::default();
        placement.add(
            "Panel",
            "plugins_wings",
            r#"Some((["org.weather"], ["org.other"]))"#,
        );
        placement.add(
            "Dock",
            "plugins_center",
            r#"Some(["org.weather", "org.weather"])"#,
        );
        placement.add("Dock", "plugins_wings", "None");
        assert_eq!(placement.label("org.weather"), "Panel · Dock");
        assert_eq!(placement.label("org.other"), "Panel");
        assert_eq!(placement.label("org.we"), "Inactive");
        placement.add("Panel", "plugins_center", "broken");
        assert_eq!(placement.label("org.we"), "Placement unknown");
    }
}
