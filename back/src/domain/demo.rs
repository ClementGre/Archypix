//! Demo fixture manifest (feature 42 §6.1) and its pure checks.

use crate::domain::tag::TagPath;
use crate::domain::tag_metadata::{
    Grouping, TagMetadata, TagMetadataPatch, TagOrder, TagSubtagPlacement, TagTileShape, TagViewMode,
    validate_metadata_path,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Files of the fixture folder that are not pictures.
pub const NON_PICTURES: &[&str] = &["manifest.toml", "ATTRIBUTION.md"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default)]
    pub hemisphere: Option<String>,
    /// Keyed by role (`main`, `friend`…), referenced by files, shares and sensitive tags.
    pub users: BTreeMap<String, DemoUser>,
    pub files: BTreeMap<String, DemoFile>,
    #[serde(default)]
    pub shares: Vec<LocalShare>,
    #[serde(default)]
    pub public_shares: Vec<PublicLink>,
    #[serde(default)]
    pub remote_shares: Vec<RemoteShare>,
    /// Role → tags flagged sensitive.
    #[serde(default)]
    pub sensitive: BTreeMap<String, Vec<String>>,
    /// Person name → anchor file (one clear face).
    #[serde(default)]
    pub people: BTreeMap<String, String>,
    /// Trip name → anchor file: names the timeline event holding it, in every library with the file.
    #[serde(default)]
    pub trips: BTreeMap<String, String>,
    /// File → the person on each detected face, left to right; `""` leaves a face alone (§6.1).
    #[serde(default)]
    pub pins: BTreeMap<String, Vec<String>>,
    /// Role → tag path → its display options, applied once the groups are named (§6.1).
    #[serde(default)]
    pub tag_display: BTreeMap<String, BTreeMap<String, TagDisplay>>,
}

/// The view options of a tag's display menus (feature 34/35), as a [`TagMetadataPatch`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagDisplay {
    pub view_mode: Option<TagViewMode>,
    pub grouping: Option<Grouping>,
    pub subtag_placement: Option<TagSubtagPlacement>,
    pub children_order: Option<TagOrder>,
    pub children_order_desc: Option<bool>,
    pub children_collapsed: Option<bool>,
    pub children_shape: Option<TagTileShape>,
    pub children_thumbnails: Option<bool>,
}

impl TagDisplay {
    pub fn patch(&self, tag_path: &str) -> TagMetadataPatch {
        TagMetadataPatch {
            tag_path: tag_path.to_string(),
            view_mode: self.view_mode,
            grouping: self.grouping.clone(),
            subtag_placement: self.subtag_placement.map(Some),
            children_order: self.children_order,
            children_order_desc: self.children_order_desc,
            children_collapsed: self.children_collapsed,
            children_shape: self.children_shape,
            children_thumbnails: self.children_thumbnails,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemoUser {
    pub username: String,
    /// Absent ⇒ random: the account never logs in.
    pub password: Option<String>,
    pub display_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemoFile {
    #[serde(default = "main_role")]
    pub owner: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Shown as the picture's creator (feature 26 plain-text form).
    pub credit: String,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalShare {
    pub from: String,
    pub to: String,
    pub tag: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicLink {
    pub owner: String,
    pub tag: String,
    pub name: String,
    pub token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteShare {
    pub direction: RemoteDirection,
    pub user: String,
    /// `@username:domain`.
    pub peer: String,
    /// Outgoing only.
    pub tag: Option<String>,
    pub name: String,
}

pub const MAIN_ROLE: &str = "main";

fn main_role() -> String {
    MAIN_ROLE.to_string()
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| format!("manifest.toml: {e}"))
    }

    pub fn main_user(&self) -> Option<&DemoUser> {
        self.users.get(MAIN_ROLE)
    }

    /// Every problem between the manifest and the folder's pictures (`name → SHA-256`).
    pub fn problems(&self, folder: &HashMap<String, String>) -> Vec<String> {
        let mut out = Vec::new();
        let role = |r: &str, what: &str, out: &mut Vec<String>| {
            if !self.users.contains_key(r) {
                out.push(format!("{what}: unknown user `{r}`"));
            }
        };
        match self.main_user() {
            None => out.push("users: a `main` user is required".into()),
            Some(u) if u.password.is_none() => out.push("users.main: a password is required (the demo button uses it)".into()),
            Some(_) => {}
        }
        if let Some(h) = self.hemisphere.as_deref().filter(|h| !["north", "south"].contains(h)) {
            out.push(format!("hemisphere: `{h}` is neither north nor south"));
        }
        let tag = |t: &str, what: String, out: &mut Vec<String>| {
            if let Err(e) = TagPath::parse(t, false) {
                out.push(format!("{what}: tag `{t}`: {e}"));
            }
        };
        for (name, f) in &self.files {
            f.tags.iter().for_each(|t| tag(t, format!("files.{name}"), &mut out));
        }
        self.shares.iter().for_each(|s| tag(&s.tag, "shares".into(), &mut out));
        self.public_shares.iter().for_each(|p| tag(&p.tag, "public_shares".into(), &mut out));
        for r in &self.remote_shares {
            r.tag.iter().for_each(|t| tag(t, "remote_shares".into(), &mut out));
        }
        for (r, tags) in &self.sensitive {
            tags.iter().for_each(|t| tag(t, format!("sensitive.{r}"), &mut out));
        }
        let mut names = HashSet::new();
        for (r, u) in &self.users {
            if !names.insert(u.username.as_str()) {
                out.push(format!("users.{r}: duplicate username `{}`", u.username));
            }
        }
        for (name, f) in &self.files {
            if !folder.contains_key(name) {
                out.push(format!("files.{name}: missing from the folder"));
            }
            role(&f.owner, &format!("files.{name}"), &mut out);
        }
        for name in folder.keys() {
            if !self.files.contains_key(name) {
                out.push(format!("{name}: not listed in the manifest"));
            }
        }
        let mut by_hash: HashMap<&str, &str> = HashMap::new();
        for (name, hash) in folder {
            if let Some(other) = by_hash.insert(hash, name) {
                out.push(format!("{name} and {other} are identical (dedup would merge them)"));
            }
        }
        for s in &self.shares {
            role(&s.from, "shares", &mut out);
            role(&s.to, "shares", &mut out);
        }
        for p in &self.public_shares {
            role(&p.owner, "public_shares", &mut out);
        }
        for r in &self.remote_shares {
            role(&r.user, "remote_shares", &mut out);
            if parse_identity(&r.peer).is_none() {
                out.push(format!("remote_shares: `{}` is not @user:domain", r.peer));
            }
            if (r.direction == RemoteDirection::Outgoing) != r.tag.is_some() {
                out.push(format!("remote_shares `{}`: a tag goes with outgoing only", r.name));
            }
        }
        for r in self.sensitive.keys() {
            role(r, "sensitive", &mut out);
        }
        for (r, tags) in &self.tag_display {
            role(r, "tag_display", &mut out);
            for (path, display) in tags {
                let checked = validate_metadata_path(path)
                    .and_then(|p| display.patch(&p).apply(TagMetadata::new(p)));
                if let Err(e) = checked {
                    out.push(format!("tag_display.{r}.{path}: {e}"));
                }
            }
        }
        for (person, file) in &self.people {
            if !self.files.contains_key(file) {
                out.push(format!("people.{person}: unknown file `{file}`"));
            }
        }
        for (trip, file) in &self.trips {
            if !self.files.contains_key(file) {
                out.push(format!("trips.{trip}: unknown file `{file}`"));
            }
        }
        for (file, faces) in &self.pins {
            let Some(f) = self.files.get(file) else {
                out.push(format!("pins: unknown file `{file}`"));
                continue;
            };
            for person in faces.iter().filter(|p| !p.is_empty()) {
                match self.people.get(person).and_then(|anchor| self.files.get(anchor)) {
                    None => out.push(format!("pins.{file}: unknown person `{person}`")),
                    Some(a) if a.owner != f.owner => {
                        out.push(format!("pins.{file}: `{person}` belongs to another user"))
                    }
                    Some(_) => {}
                }
            }
        }
        out.sort();
        out
    }
}

/// `@user:domain` → `(user, domain)`.
pub fn parse_identity(s: &str) -> Option<(&str, &str)> {
    let (user, domain) = s.strip_prefix('@')?.split_once(':')?;
    (!user.is_empty() && !domain.is_empty()).then_some((user, domain))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
        [users.main]
        username = "demo"
        password = "archypix-demo"
        display_name = "Alex"
        [users.friend]
        username = "sam"
        display_name = "Sam"
        [files."a.jpg"]
        credit = "X · CC0"
        [files."b.jpg"]
        owner = "friend"
        credit = "Y · CC0"
        [[shares]]
        from = "friend"
        to = "main"
        tag = "Trips"
        name = "Trips"
        [[remote_shares]]
        direction = "incoming"
        user = "main"
        peer = "@jules:example.org"
        name = "Wedding"
        [people]
        Alice = "a.jpg"
    "#;

    fn folder(files: &[(&str, &str)]) -> HashMap<String, String> {
        files.iter().map(|(n, h)| (n.to_string(), h.to_string())).collect()
    }

    #[test]
    fn a_matching_folder_has_no_problem() {
        let m = Manifest::parse(MANIFEST).unwrap();
        assert!(m.problems(&folder(&[("a.jpg", "1"), ("b.jpg", "2")])).is_empty());
    }

    #[test]
    fn missing_unlisted_and_duplicate_files_are_reported() {
        let m = Manifest::parse(MANIFEST).unwrap();
        let p = m.problems(&folder(&[("a.jpg", "1"), ("c.jpg", "1")]));
        assert_eq!(p.len(), 3, "{p:?}");
        assert!(p.iter().any(|e| e.contains("b.jpg: missing")));
        assert!(p.iter().any(|e| e.contains("c.jpg: not listed")));
        assert!(p.iter().any(|e| e.contains("identical")));
    }

    #[test]
    fn unknown_roles_and_bad_peers_are_reported() {
        let text = MANIFEST.replace("from = \"friend\"", "from = \"ghost\"").replace("@jules:", "jules:");
        let p = Manifest::parse(&text).unwrap().problems(&folder(&[("a.jpg", "1"), ("b.jpg", "2")]));
        assert!(p.iter().any(|e| e.contains("unknown user `ghost`")));
        assert!(p.iter().any(|e| e.contains("not @user:domain")));
    }

    #[test]
    fn bad_tags_hemisphere_and_missing_main_password_are_reported() {
        let text = format!(
            "hemisphere = \"east\"\n{}",
            MANIFEST.replace("tag = \"Trips\"", "tag = \"Trips/2019\"").replace("password = \"archypix-demo\"\n", "")
        );
        let p = Manifest::parse(&text).unwrap().problems(&folder(&[("a.jpg", "1"), ("b.jpg", "2")]));
        assert!(p.iter().any(|e| e.contains("Trips/2019")), "{p:?}");
        assert!(p.iter().any(|e| e.contains("neither north nor south")), "{p:?}");
        assert!(p.iter().any(|e| e.contains("users.main: a password")), "{p:?}");
    }

    #[test]
    fn pins_and_trips_must_name_known_files_and_people() {
        let text = format!(
            "{MANIFEST}\n[pins]\n\"a.jpg\" = [\"\", \"Alice\", \"Zoe\"]\n\"b.jpg\" = [\"Alice\"]\n\"c.jpg\" = []\n[trips]\n\"Rome\" = \"d.jpg\""
        );
        let p = Manifest::parse(&text).unwrap().problems(&folder(&[("a.jpg", "1"), ("b.jpg", "2")]));
        assert_eq!(p.len(), 4, "{p:?}");
        assert!(p.iter().any(|e| e.contains("trips.Rome: unknown file `d.jpg`")));
        assert!(p.iter().any(|e| e.contains("unknown person `Zoe`")));
        assert!(p.iter().any(|e| e.contains("pins.b.jpg: `Alice` belongs to another user")));
        assert!(p.iter().any(|e| e.contains("unknown file `c.jpg`")));
    }

    #[test]
    fn tag_display_options_are_checked() {
        let ok = format!("{MANIFEST}\n[tag_display.main]\nTimeline = {{ grouping = {{ captured_at = {{ kind = \"none\" }} }} }}\n\"Places.Lyon\" = {{ grouping = {{ captured_at = {{ kind = \"year\" }} }}, children_shape = \"round\" }}");
        let m = Manifest::parse(&ok).unwrap();
        assert!(m.problems(&folder(&[("a.jpg", "1"), ("b.jpg", "2")])).is_empty());
        let patch = m.tag_display["main"]["Places.Lyon"].patch("Places.Lyon");
        assert_eq!(patch.children_shape, Some(TagTileShape::Round));

        let bad = format!("{MANIFEST}\n[tag_display.ghost]\nTimeline = {{ grouping = {{ filename = {{ kind = \"year\" }} }} }}");
        let p = Manifest::parse(&bad).unwrap().problems(&folder(&[("a.jpg", "1"), ("b.jpg", "2")]));
        assert!(p.iter().any(|e| e.contains("unknown user `ghost`")), "{p:?}");
        assert!(p.iter().any(|e| e.contains("tag_display.ghost.Timeline")), "{p:?}");
        assert!(Manifest::parse(&format!("{MANIFEST}\n[tag_display.main]\nTimeline = {{ colour = \"red\" }}")).is_err());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(Manifest::parse(&format!("{MANIFEST}\nbogus = 1")).is_err());
    }
}
