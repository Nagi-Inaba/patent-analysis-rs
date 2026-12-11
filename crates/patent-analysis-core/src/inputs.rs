use std::collections::HashSet;
use std::ffi::OsStr;

use serde_json::{Map, Value};

use crate::{
    InspectError,
    access::{self, MAX_BYTES},
    catalog::Catalog,
    csv_v2::{self, Projection},
    normalize::{Profiles, RoleKind, classification::Level, date},
    population::{Family, Filter, Matcher},
    unicode16::trim,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    Count,
    Sum,
    Average,
    Max,
    Min,
}

impl Measure {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "count" => Self::Count,
            "sum" => Self::Sum,
            "average" => Self::Average,
            "max" => Self::Max,
            "min" => Self::Min,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Sum => "sum",
            Self::Average => "average",
            Self::Max => "max",
            Self::Min => "min",
        }
    }
}

pub struct AnalysisSpec {
    pub role_index: usize,
    pub measure: Measure,
    pub measure_index: Option<usize>,
    pub top_n: usize,
    pub include_other: bool,
    pub(crate) document: Value,
    pub(crate) roles: Vec<String>,
    pub(crate) normalized_roles: Vec<RoleKind>,
    pub(crate) profiles: Profiles,
    pub(crate) bindings: Map<String, Value>,
    pub(crate) use_profile: bool,
    pub(crate) has_profile: bool,
    valid_levels: bool,
    pub(crate) filters: Vec<Filter>,
    pub(crate) family: Option<Family>,
}

pub struct NormalizedRow {
    pub ordinal: usize,
    pub values: Vec<Vec<String>>,
    pub family_id: String,
    pub date: String,
}

fn role_index(roles: &mut Vec<String>, role: &str) -> usize {
    roles
        .iter()
        .position(|known| known == role)
        .unwrap_or_else(|| {
            roles.push(role.to_owned());
            roles.len() - 1
        })
}

fn filter_role(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|role| !role.is_empty() && *role == trim(role) && role.chars().count() <= 64)
}

fn year_range(start: &Value, end: &Value) -> Option<(i64, i64)> {
    let (start, end) = (start.as_i64()?, end.as_i64()?);
    (1800 <= start && start <= end && end <= 2199).then_some((start, end))
}

fn target_set(value: &Value) -> Option<HashSet<String>> {
    let entries = value.as_array()?;
    if entries.is_empty() || entries.len() > 1000 {
        return None;
    }
    let mut values = HashSet::new();
    for entry in entries {
        let target = entry.as_str().filter(|text| !text.is_empty())?;
        if !values.insert(target.to_owned()) {
            return None;
        }
    }
    Some(values)
}

pub(crate) fn filters_and_roles(
    population: &Value,
    roles: &mut Vec<String>,
) -> Option<Vec<Filter>> {
    let filters = population["filters"].as_array()?;
    let selections = population["selection_sets"].as_array()?;
    if filters.len() + selections.len() > 64 {
        return None;
    }
    let mut output = Vec::new();
    for item in filters {
        let role = role_index(roles, filter_role(&item["role"])?);
        let mut exclude = item["effect"] == "exclude";
        let matcher = match item["match"].as_str()? {
            "exact" => Matcher::Exact(item["value"].as_str().filter(|s| !s.is_empty())?.to_owned()),
            "one_of" => Matcher::Set(target_set(&item["values"])?),
            "year" => {
                let (start, end) = year_range(&item["value"], &item["value"])?;
                Matcher::Year(start, end)
            }
            "year_range" | "outside_year_range" => {
                let (start, end) = year_range(&item["start_year"], &item["end_year"])?;
                exclude ^= item["match"] == "outside_year_range";
                Matcher::Year(start, end)
            }
            _ => return None,
        };
        output.push(Filter {
            role,
            exclude,
            matcher,
            limit: None,
        });
    }
    for item in selections {
        let role = role_index(roles, filter_role(&item["dimension_role"])?);
        let limit = if item.get("source_date_role").is_some() {
            let date = role_index(roles, filter_role(&item["source_date_role"])?);
            let (start, end) = year_range(&item["start_year"], &item["end_year"])?;
            Some((date, start, end))
        } else {
            None
        };
        output.push(Filter {
            role,
            exclude: item["mode"] == "exclude",
            matcher: Matcher::Set(target_set(&item["values"])?),
            limit,
        });
    }
    Some(output)
}

impl AnalysisSpec {
    pub fn measure_role(&self) -> Option<&str> {
        self.measure_index.map(|index| self.roles[index].as_str())
    }

    pub(crate) fn new(
        value: Value,
        required: &[&str],
        levels: &[(&str, Level)],
        check_bindings: bool,
    ) -> Option<Self> {
        let parameters = &value["parameters"];
        let mut roles = Vec::new();
        for role in required {
            role_index(&mut roles, role);
        }
        let measure = match parameters
            .get("measure")
            .and_then(Value::as_str)
            .unwrap_or("count")
        {
            "count" => Measure::Count,
            "sum" => Measure::Sum,
            "average" => Measure::Average,
            "max" => Measure::Max,
            "min" => Measure::Min,
            _ => return None,
        };
        let measure_index = if measure == Measure::Count {
            None
        } else {
            let name = trim(parameters["measure_role"].as_str()?);
            if name.is_empty() {
                return None;
            }
            Some(role_index(&mut roles, name))
        };
        let top_n = match parameters.get("top_n") {
            Some(n) => n.as_i64()? as usize,
            None => 10,
        };
        let include_other = parameters["include_other"].as_bool().unwrap_or(true);
        let population = &value["population"];
        let filters = filters_and_roles(population, &mut roles)?;
        if roles.len() > 64 && check_bindings {
            return None;
        }
        let valid_levels = levels
            .iter()
            .all(|(name, _)| roles.iter().any(|role| role == name));
        let profiles = Profiles::read(&value);
        let is_text = value["analysis_id"]
            .as_str()
            .and_then(crate::contracts::registry::text)
            .is_some();
        let normalized_roles = roles
            .iter()
            .map(|name| {
                let level = levels
                    .iter()
                    .find_map(|(role, level)| (*role == name).then_some(*level));
                let matches = |role: &Value| role.as_str().is_some_and(|role| trim(role) == name);
                if is_text
                    && (parameters["text_roles"]
                        .as_array()
                        .is_some_and(|roles| roles.iter().any(matches))
                        || matches(&parameters["id_role"])
                        || matches(&parameters["title_role"]))
                {
                    return RoleKind::RawText;
                }
                let base = if is_text && matches(&parameters["date_role"]) {
                    RoleKind::Year
                } else {
                    RoleKind::from_role(name, level)
                };
                profiles.role(name, base, parameters)
            })
            .collect();
        let family = match population["family_mode"].as_str()? {
            "records" => None,
            "earliest" => {
                let name = filter_role(&population["family_role"])?;
                let role = role_index(&mut roles, name);
                let date = if population.get("date_role").is_some() {
                    let date = filter_role(&population["date_role"])?;
                    Some((role_index(&mut roles, date), date.to_owned()))
                } else {
                    None
                };
                Some(Family {
                    role,
                    name: name.to_owned(),
                    date,
                })
            }
            _ => return None,
        };
        let resolution = &value["resolution"];
        let bindings = resolution["bindings"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let profile = resolution["profile"].as_str();
        if profile.is_some_and(|name| name != "column-alias.v2") {
            return None;
        }
        let mut used = HashSet::new();
        let mut complete = true;
        for role in &roles {
            if let Some(column) = bindings.get(role).and_then(Value::as_str) {
                if !used.insert(column) && check_bindings {
                    return None;
                }
            } else {
                complete = false;
            }
        }
        if !complete && profile.is_none() && check_bindings {
            return None;
        }
        let has_profile = profile.is_some();
        Some(Self {
            role_index: 0,
            measure,
            measure_index,
            top_n,
            include_other,
            document: value,
            roles,
            normalized_roles,
            profiles,
            bindings,
            use_profile: !complete && has_profile,
            has_profile,
            valid_levels,
            filters,
            family,
        })
    }
}

struct Projected<'a> {
    spec: &'a AnalysisSpec,
    catalog: &'a Catalog,
    slots: Vec<Option<usize>>,
    cells: Vec<String>,
    rows: Vec<NormalizedRow>,
    contributions: usize,
    bindings: Option<Map<String, Value>>,
}

impl Projection for Projected<'_> {
    fn bind(&mut self, header: &[String]) -> Result<(), InspectError> {
        let columns = self
            .catalog
            .resolve_roles(
                header,
                &self.spec.roles,
                &self.spec.bindings,
                self.spec.use_profile,
            )
            .map_err(|_| InspectError::Invalid)?;
        if !self.spec.valid_levels || self.spec.normalized_roles.len() > 64 {
            return Err(InspectError::Invalid);
        }
        self.slots.resize(header.len(), None);
        for (slot, column) in columns.0.into_iter().enumerate() {
            self.slots[column] = Some(slot);
            if let Some(bindings) = &mut self.bindings {
                bindings.insert(
                    self.spec.roles[slot].clone(),
                    Value::String(header[column].clone()),
                );
            }
        }
        Ok(())
    }

    fn capture(&self, column: usize) -> bool {
        self.slots.get(column).is_some_and(Option::is_some)
    }

    fn cell(&mut self, column: usize, value: String) {
        let slot = self.slots[column].expect("captured column is mapped");
        self.cells[slot] = value;
    }

    fn row(&mut self, ordinal: usize) -> Result<(), InspectError> {
        let mut values = Vec::with_capacity(self.spec.normalized_roles.len());
        for (&kind, cell) in self.spec.normalized_roles.iter().zip(&self.cells) {
            let normalized = kind.normalize(cell)?;
            self.contributions += normalized.len();
            if self.contributions > 2_000_000 {
                return Err(InspectError::Invalid);
            }
            values.push(normalized);
        }
        let (family_id, date) = if let Some(family) = &self.spec.family {
            (
                self.cells[family.role].clone(),
                family.date.as_ref().map_or_else(String::new, |(index, _)| {
                    let raw = &self.cells[*index];
                    if self.spec.profiles.date {
                        match date::auto(raw) {
                            Some(date::AutoDate::Day(day)) => day.to_string(),
                            _ => String::new(),
                        }
                    } else {
                        raw.clone()
                    }
                }),
            )
        } else {
            (String::new(), String::new())
        };
        self.rows.push(NormalizedRow {
            ordinal,
            values,
            family_id,
            date,
        });
        Ok(())
    }
}

impl<'a> Projected<'a> {
    fn new(spec: &'a AnalysisSpec, catalog: &'a Catalog) -> Self {
        Self {
            spec,
            catalog,
            slots: Vec::new(),
            cells: vec![String::new(); spec.roles.len()],
            rows: Vec::new(),
            contributions: 0,
            bindings: None,
        }
    }
}

pub(crate) fn project_dataset(
    dataset: &crate::dataset::Dataset,
    catalog: &Catalog,
    spec: &AnalysisSpec,
) -> Result<Vec<NormalizedRow>, InspectError> {
    let mut projection = Projected::new(spec, catalog);
    project_records(dataset, &mut projection)?;
    Ok(projection.rows)
}

fn project_records(
    dataset: &crate::dataset::Dataset,
    projection: &mut Projected<'_>,
) -> Result<(), InspectError> {
    projection.bind(&dataset.header)?;
    for (index, row) in dataset.rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            if projection.capture(column) {
                projection.cell(column, cell.clone());
            }
        }
        projection.row(index + 1)?;
    }
    Ok(())
}

pub fn read_rows(
    source: &OsStr,
    root: &OsStr,
    spec: &AnalysisSpec,
) -> Result<(usize, Vec<NormalizedRow>), InspectError> {
    load_rows(source, root, spec, None)
}

pub(crate) fn load_rows(
    source: &OsStr,
    root: &OsStr,
    spec: &AnalysisSpec,
    bindings: Option<&mut Value>,
) -> Result<(usize, Vec<NormalizedRow>), InspectError> {
    let catalog = Catalog::load().ok_or(InspectError::Invalid)?;
    let mut projection = Projected::new(spec, &catalog);
    if bindings.is_some() {
        projection.bindings = Some(Map::new());
    }
    let count = if crate::dataset::is_json(source) {
        let dataset = crate::dataset::read_v2(source, root)?;
        project_records(&dataset, &mut projection)?;
        dataset.rows.len()
    } else {
        let reader = access::open_verified_reader(source, root, MAX_BYTES)?;
        csv_v2::scan_projected(reader, &catalog, &mut projection)?
    };
    if let Some(bindings) = bindings {
        *bindings = Value::Object(projection.bindings.unwrap());
    }
    Ok((count, projection.rows))
}
