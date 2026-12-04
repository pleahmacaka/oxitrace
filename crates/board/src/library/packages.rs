// ported from: core/library/Packages.java

use super::package::{Package, PackageParts};
use crate::java_string::equals_ignore_case;

#[derive(Clone, Debug, Default)]
pub struct Packages {
    packages: Vec<Package>,
}

fn strip_numeric_suffix(name: &str) -> &str {
    match name.rfind("::") {
        Some(i) if i + 2 < name.len() && name[i + 2..].chars().all(|c| c.is_ascii_digit()) => {
            &name[..i]
        }
        _ => name,
    }
}

impl Packages {
    pub fn new() -> Packages {
        Packages::default()
    }

    fn find(&self, is_front: bool, matches: impl Fn(&Package) -> bool) -> Option<&Package> {
        let mut other_side = None;

        for package in &self.packages {
            if matches(package) {
                if package.is_front == is_front {
                    return Some(package);
                }

                other_side = Some(package);
            }
        }

        other_side
    }

    pub fn get_by_name(&self, name: &str, is_front: bool) -> Option<&Package> {
        if let Some(found) = self.find(is_front, |p| p.name == name) {
            return Some(found);
        }

        if let Some(found) = self.find(is_front, |p| equals_ignore_case(&p.name, name)) {
            return Some(found);
        }

        let base_name = strip_numeric_suffix(name);

        if !equals_ignore_case(base_name, name) {
            return self.find(is_front, |p| equals_ignore_case(&p.name, base_name));
        }

        None
    }

    pub fn get(&self, package_id: i32) -> &Package {
        &self.packages[(package_id - 1) as usize]
    }

    pub fn count(&self) -> usize {
        self.packages.len()
    }

    pub fn all(&self) -> &[Package] {
        &self.packages
    }

    pub fn add(&mut self, name: String, parts: PackageParts) -> &Package {
        let id = self.packages.len() as i32 + 1;
        self.packages.push(Package::new(name, id, parts));

        self.packages.last().expect("just added")
    }

    pub fn add_unnamed(&mut self, pins: Vec<super::package::PackagePin>) -> &Package {
        let name = format!("Package#{}", self.packages.len() + 1);

        self.add(
            name,
            PackageParts {
                pins,
                outline: None,
                outline_widths: None,
                outline_is_closed: None,
                keepouts: Vec::new(),
                via_keepouts: Vec::new(),
                place_keepouts: Vec::new(),
                is_front: true,
            },
        )
    }
}
