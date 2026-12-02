//! Offline reverse geocoding (feature 40 §4.2): a k-d tree over GeoNames `cities500` with admin1/2
//! and country names (ASCII forms), and the spherical helpers the timeline model shares. Pure.

use kiddo::{ImmutableKdTree, SquaredEuclidean};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::BufRead;

pub const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// A point as `(lat, lng)` in degrees.
pub type LatLng = (f64, f64);

/// Great-circle distance in metres.
pub fn distance_m(a: LatLng, b: LatLng) -> f64 {
    let (la, lb) = (a.0.to_radians(), b.0.to_radians());
    let dlat = lb - la;
    let dlng = (b.1 - a.1).to_radians();
    let h = (dlat / 2.0).sin().powi(2) + la.cos() * lb.cos() * (dlng / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * h.sqrt().min(1.0).asin()
}

fn unit(p: LatLng) -> [f64; 3] {
    let (lat, lng) = (p.0.to_radians(), p.1.to_radians());
    [lat.cos() * lng.cos(), lat.cos() * lng.sin(), lat.sin()]
}

/// The squared chord on the unit sphere of an arc of `m` metres.
fn chord2(m: f64) -> f64 {
    let c = 2.0
        * (m / (2.0 * EARTH_RADIUS_M))
            .min(std::f64::consts::FRAC_PI_2)
            .sin();
    c * c
}

/// A static spatial index over points (indices into the input slice).
pub struct Index {
    tree: Option<ImmutableKdTree<f64, 3>>,
}

impl Index {
    pub fn new(points: &[LatLng]) -> Self {
        let xyz: Vec<[f64; 3]> = points.iter().copied().map(unit).collect();
        Self {
            tree: (!xyz.is_empty())
                .then(|| ImmutableKdTree::new_from_slice(&xyz).ok())
                .flatten(),
        }
    }

    pub fn nearest(&self, p: LatLng) -> Option<usize> {
        let tree = self.tree.as_ref()?;
        let n = tree
            .query(&unit(p))
            .nearest_one::<SquaredEuclidean<f64>>()
            .execute();
        Some(n.item as usize)
    }

    /// Every point within `radius_m` of `p`, unordered.
    pub fn within(&self, p: LatLng, radius_m: f64) -> Vec<usize> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        tree.query(&unit(p))
            .within::<SquaredEuclidean<f64>>(chord2(radius_m))
            .unsorted()
            .execute()
            .into_iter()
            .map(|r| r.item as usize)
            .collect()
    }
}

/// A reverse-geocoded place, by ASCII names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub city: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub country: String,
    pub country_code: String,
}

struct City {
    name: String,
    country: String,
    admin1: String,
    admin2: String,
}

/// GeoNames `cities500` with its admin and country names.
pub struct Gazetteer {
    index: Index,
    cities: Vec<City>,
    /// `CC.A1` → name; `CC.A1.A2` → name; `CC` → country.
    admin1: HashMap<String, String>,
    admin2: HashMap<String, String>,
    countries: HashMap<String, String>,
}

/// The tab-separated rows of a GeoNames file, skipping comments.
fn rows(r: impl BufRead) -> impl Iterator<Item = std::io::Result<Vec<String>>> {
    r.lines().filter_map(|l| match l {
        Ok(l) if l.starts_with('#') || l.trim().is_empty() => None,
        Ok(l) => Some(Ok(l
            .trim_end_matches('\r')
            .split('\t')
            .map(str::to_string)
            .collect())),
        Err(e) => Some(Err(e)),
    })
}

fn names(r: impl BufRead, key: usize, name: usize) -> std::io::Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    for row in rows(r) {
        let row = row?;
        if let (Some(k), Some(n)) = (row.get(key), row.get(name)) {
            out.insert(k.clone(), n.clone());
        }
    }
    Ok(out)
}

impl Gazetteer {
    /// Parse the GeoNames dumps: `cities500.txt`, `admin1CodesASCII.txt`, `admin2Codes.txt`,
    /// `countryInfo.txt` (ASCII name columns).
    pub fn parse(
        cities: impl BufRead,
        admin1: impl BufRead,
        admin2: impl BufRead,
        countries: impl BufRead,
    ) -> std::io::Result<Self> {
        let mut points = Vec::new();
        let mut out = Vec::new();
        for row in rows(cities) {
            let row = row?;
            let field = |i: usize| row.get(i).map(String::as_str).unwrap_or_default();
            let (Ok(lat), Ok(lng)) = (field(4).parse::<f64>(), field(5).parse::<f64>()) else {
                continue;
            };
            // City sections (`Lyon 02`) and gone places name no city.
            if matches!(field(7), "PPLX" | "PPLH" | "PPLQ" | "PPLW" | "PPLCH") {
                continue;
            }
            points.push((lat, lng));
            out.push(City {
                name: field(2).to_string(),
                country: field(8).to_string(),
                admin1: field(10).to_string(),
                admin2: field(11).to_string(),
            });
        }
        Ok(Self {
            index: Index::new(&points),
            cities: out,
            admin1: names(admin1, 0, 2)?,
            admin2: names(admin2, 0, 2)?,
            countries: names(countries, 0, 4)?,
        })
    }

    pub fn len(&self) -> usize {
        self.cities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cities.is_empty()
    }

    /// The nearest city's place.
    pub fn place(&self, p: LatLng) -> Option<Place> {
        let c = &self.cities[self.index.nearest(p)?];
        let a1 = format!("{}.{}", c.country, c.admin1);
        let a2 = format!("{a1}.{}", c.admin2);
        Some(Place {
            city: c.name.clone(),
            admin2: (!c.admin2.is_empty())
                .then(|| self.admin2.get(&a2).cloned())
                .flatten(),
            region: (!c.admin1.is_empty())
                .then(|| self.admin1.get(&a1).cloned())
                .flatten(),
            country: self
                .countries
                .get(&c.country)
                .cloned()
                .unwrap_or_else(|| c.country.clone()),
            country_code: c.country.clone(),
        })
    }
}

/// A tiny gazetteer for tests (unit and DB suites), in the GeoNames formats.
#[doc(hidden)]
pub mod fixtures {
    use super::Gazetteer;

    /// A tiny gazetteer in the GeoNames formats: Lyon, Villeurbanne, Paris, Rome, Naples, Vannes.
    pub fn synthetic() -> Gazetteer {
        Gazetteer::parse(
            SYNTHETIC_CITIES.as_bytes(),
            SYNTHETIC_ADMIN1.as_bytes(),
            SYNTHETIC_ADMIN2.as_bytes(),
            SYNTHETIC_COUNTRIES.as_bytes(),
        )
        .unwrap()
    }

    pub const SYNTHETIC_CITIES: &str = "\
        1\tLyon\tLyon\t\t45.75\t4.85\tP\tPPLA\tFR\t\t84\t69\t\t\t500000\t\t\t\t\n\
        2\tVilleurbanne\tVilleurbanne\t\t45.77\t4.88\tP\tPPL\tFR\t\t84\t69\t\t\t150000\t\t\t\t\n\
        3\tParis\tParis\t\t48.85\t2.35\tP\tPPLC\tFR\t\t11\t75\t\t\t2000000\t\t\t\t\n\
        4\tRoma\tRome\t\t41.89\t12.48\tP\tPPLC\tIT\t\t07\tRM\t\t\t2800000\t\t\t\t\n\
        5\tNapoli\tNaples\t\t40.85\t14.27\tP\tPPLA\tIT\t\t04\tNA\t\t\t960000\t\t\t\t\n\
        6\tVannes\tVannes\t\t47.66\t-2.76\tP\tPPLA2\tFR\t\t53\t56\t\t\t53000\t\t\t\t\n\
        7\tLyon 02\tLyon 02\t\t45.76\t4.84\tP\tPPLX\tFR\t\t84\t69\t\t\t30000\t\t\t\t\n\
    ";
    pub const SYNTHETIC_ADMIN1: &str = "FR.84\tAuvergne-Rhône-Alpes\tAuvergne-Rhone-Alpes\t1\n\
    FR.11\tÎle-de-France\tIle-de-France\t2\nIT.07\tLazio\tLazio\t3\nIT.04\tCampania\tCampania\t4\n\
    FR.53\tBretagne\tBrittany\t5\n";
    pub const SYNTHETIC_ADMIN2: &str =
        "FR.84.69\tRhône\tRhone\t1\nFR.53.56\tMorbihan\tMorbihan\t2\n";
    pub const SYNTHETIC_COUNTRIES: &str = "#ISO\tISO3\tISO-Numeric\tfips\tCountry\n\
    FR\tFRA\t250\tFR\tFrance\nIT\tITA\t380\tIT\tItaly\n";
}

#[cfg(test)]
mod tests {
    use super::fixtures::synthetic;
    use super::*;

    #[test]
    fn nearest_city_with_names() {
        let g = synthetic();
        assert_eq!(g.len(), 6);
        let p = g.place((45.76, 4.84)).unwrap();
        assert_eq!(
            (
                p.city.as_str(),
                p.admin2.as_deref(),
                p.region.as_deref(),
                p.country.as_str()
            ),
            (
                "Lyon",
                Some("Rhone"),
                Some("Auvergne-Rhone-Alpes"),
                "France"
            )
        );
        let p = g.place((40.9, 14.2)).unwrap();
        assert_eq!(
            (p.city.as_str(), p.admin2, p.country_code.as_str()),
            ("Naples", None, "IT")
        );
    }

    #[test]
    fn distances_and_radius_queries() {
        let lyon = (45.75, 4.85);
        let d = distance_m(lyon, (48.85, 2.35));
        assert!((d - 392_000.0).abs() < 5_000.0, "{d}");
        let idx = Index::new(&[lyon, (45.755, 4.85), (48.85, 2.35)]);
        let mut near = idx.within(lyon, 1_000.0);
        near.sort();
        assert_eq!(near, [0, 1]);
        assert_eq!(idx.nearest((48.0, 2.0)), Some(2));
        assert!(Index::new(&[]).within(lyon, 1e6).is_empty());
    }
}
