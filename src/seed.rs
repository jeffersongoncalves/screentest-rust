//! Seeders and factories for the temp project (`SeedService`): the login user,
//! explicit `seed.models`, and auto-detected Resources ordered by their
//! foreign keys, all called from one `ScreentestSeeder`.

use crate::analyzer::{self, Field, Resource};
use crate::config::{Config, ModelSeed, R, class_basename, fail, php_number};
use crate::proc::{php_binary, run_or_fail};
use serde_json::Value;

const FACTORY_STUB: &str = include_str!("../stubs/factory.php.stub");
const SEEDER_STUB: &str = include_str!("../stubs/seeder.php.stub");

/// Generate and run the seeders; returns the warnings to print.
pub fn generate_and_run(config: &Config, project: &str, plugin: &str) -> R<Vec<String>> {
    let mut warnings = Vec::new();
    let mut seeders: Vec<String> = Vec::new();
    let mut deferred: Vec<String> = Vec::new();

    // 1. Login user (named apart from Screentest{Model}Seeder so an explicit
    // seed.models entry for the login model doesn't collide with it)
    let user = &config.seed.user;
    write(
        project,
        "ScreentestLoginUserSeeder",
        &format!(
            "<?php

namespace Database\\Seeders;

use Illuminate\\Database\\Seeder;
use Illuminate\\Support\\Facades\\Hash;

class ScreentestLoginUserSeeder extends Seeder
{{
    public function run(): void
    {{
        \\{}::create([
            'name' => '{}',
            'email' => '{}',
            'password' => Hash::make('{}'),
        ]);
    }}
}}",
            user.model, user.name, user.email, user.password
        ),
    )?;
    seeders.push("ScreentestLoginUserSeeder".into());

    // 2. Explicit models first: explicit config (attributes) wins over auto-detection.
    // after_resources ones run after the auto-detected seeders (FK to their rows).
    for model in &config.seed.models {
        let class = format!("Screentest{}Seeder", class_basename(&model.model));
        if seeders.contains(&class) || deferred.contains(&class) {
            continue;
        }
        explicit_model_seeder(model, project)?;
        if model.after_resources {
            deferred.push(class);
        } else {
            seeders.push(class);
        }
    }

    // 3. Auto-detected resources not configured above.
    if config.seed.auto_detect {
        let analysis = analyzer::analyze(plugin, &[])?;
        let ordered = order_by_dependency(&analysis.resources);
        let reserved: Vec<String> = seeders.iter().chain(&deferred).cloned().collect();
        for resource in ordered {
            let class = format!("Screentest{}Seeder", resource.model_short);
            if reserved.contains(&class) {
                continue;
            }
            let count = config
                .seed
                .models
                .iter()
                .find(|m| m.model == resource.model)
                .map_or(10, |m| m.count);
            let factory = format!(
                "{project}/database/factories/{}Factory.php",
                resource.model_short
            );
            if !std::path::Path::new(&factory).exists() {
                let fields = factory_definition(resource, &mut warnings);
                put_file(
                    &factory,
                    &FACTORY_STUB
                        .replace("{{MODEL_CLASS}}", &resource.model)
                        .replace("{{MODEL_SHORT}}", &resource.model_short)
                        .replace("{{FIELDS}}", &fields),
                )?;
            }
            write(
                project,
                &class,
                &seeder_from_stub(&resource.model, &resource.model_short, &class, count),
            )?;
            seeders.push(class);
        }
    }

    // 4. Master seeder
    let calls: Vec<String> = seeders
        .iter()
        .chain(&deferred)
        .map(|c| format!("            {c}::class,"))
        .collect();
    write(
        project,
        "ScreentestSeeder",
        &format!(
            "<?php

namespace Database\\Seeders;

use Illuminate\\Database\\Seeder;

class ScreentestSeeder extends Seeder
{{
    public function run(): void
    {{
        $this->call([
{}
        ]);
    }}
}}",
            calls.join("\n")
        ),
    )?;

    // 5. Run it
    run_or_fail(
        &format!(
            "{} artisan db:seed --class=ScreentestSeeder --force",
            php_binary()
        ),
        Some(project),
        120,
    )?;
    Ok(warnings)
}

fn put_file(path: &str, content: &str) -> R<()> {
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, content).map_err(|e| fail(format!("{path}: {e}")))
}

fn write(project: &str, class: &str, content: &str) -> R<()> {
    put_file(&format!("{project}/database/seeders/{class}.php"), content)
}

fn seeder_from_stub(model: &str, short: &str, class: &str, count: i64) -> String {
    SEEDER_STUB
        .replace("{{MODEL_CLASS}}", model)
        .replace("{{MODEL_SHORT}}", short)
        .replace("{{SEEDER_CLASS}}", class)
        .replace("{{COUNT}}", &count.to_string())
}

fn explicit_model_seeder(model: &ModelSeed, project: &str) -> R<()> {
    let short = class_basename(&model.model);
    let class = format!("Screentest{short}Seeder");
    let content = match &model.attributes {
        Some(attributes) => format!(
            "<?php

namespace Database\\Seeders;

use Illuminate\\Database\\Seeder;
use {};

class {class} extends Seeder
{{
    public function run(): void
    {{
        {short}::factory()->count({})->create({});
    }}
}}",
            model.model,
            model.count,
            attributes_array(attributes)
        ),
        None => seeder_from_stub(&model.model, &short, &class, model.count),
    };
    write(project, &class, &content)
}

fn attributes_array(attributes: &[(String, Value)]) -> String {
    let pairs: Vec<String> = attributes
        .iter()
        .map(|(k, v)| match v {
            Value::String(s) => format!("'{k}' => '{s}'"),
            Value::Bool(b) => format!("'{k}' => {b}"),
            Value::Number(n) => format!("'{k}' => {}", php_number(n)),
            Value::Null => format!("'{k}' => null"),
            _ => format!("'{k}' => 'Array'"),
        })
        .collect();
    format!("[{}]", pairs.join(", "))
}

fn factory_definition(resource: &Resource, warnings: &mut Vec<String>) -> String {
    resource
        .fields
        .iter()
        .filter_map(|f| faker(f, warnings).map(|e| format!("            '{}' => {e},", f.name)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn faker(field: &Field, warnings: &mut Vec<String>) -> Option<String> {
    Some(
        match field.component.as_str() {
            "TextInput" => text_input(field),
            "Textarea" => "$this->faker->paragraph()",
            "RichEditor" => "'<p>' . $this->faker->paragraph() . '</p>'",
            "Toggle" | "Checkbox" => "$this->faker->boolean()",
            "Select" => return Some(select(field, warnings)),
            "DatePicker" => "$this->faker->date()",
            "DateTimePicker" => "$this->faker->dateTime()",
            "ColorPicker" => "$this->faker->hexColor()",
            "FileUpload" => return None,
            _ => "$this->faker->word()",
        }
        .to_string(),
    )
}

fn text_input(field: &Field) -> &'static str {
    let name = field.name.to_lowercase();
    if name.contains("email") {
        "$this->faker->safeEmail()"
    } else if name.contains("name") {
        "$this->faker->name()"
    } else if name.contains("title") {
        "$this->faker->sentence(4)"
    } else if name.contains("phone") {
        "$this->faker->phoneNumber()"
    } else if name.contains("url") || name.contains("website") {
        "$this->faker->url()"
    } else if field.is_numeric {
        "$this->faker->numberBetween(0, 100)"
    } else {
        "$this->faker->word()"
    }
}

fn select(field: &Field, warnings: &mut Vec<String>) -> String {
    if let Some(model) = &field.relation_model {
        return format!("\\{model}::factory()");
    }
    if let Some(options) = field.options.as_ref().filter(|o| !o.is_empty()) {
        // The keys are the stored values; labels are display text only.
        let keys: Vec<&str> = options.iter().map(|(k, _)| k.as_str()).collect();
        return format!("$this->faker->randomElement(['{}'])", keys.join("', '"));
    }
    if field.options_unresolved {
        warnings.push(format!(
            "could not determine valid options for '{}', defaulting to a free-text word — likely to write an invalid value",
            field.name
        ));
    }
    "$this->faker->word()".into()
}

/// Depth-first topological order: a resource after the ones its
/// `Select('x_id')`/`*_id` fields point at.
fn order_by_dependency(resources: &[Resource]) -> Vec<&Resource> {
    let mut map: Vec<(&str, &Resource)> = Vec::new();
    for r in resources {
        match map.iter_mut().find(|(m, _)| *m == r.model) {
            Some(e) => e.1 = r,
            None => map.push((&r.model, r)),
        }
    }
    let lookup = |m: &str| map.iter().find(|(k, _)| *k == m).map(|(_, r)| *r);
    let deps = |r: &Resource| {
        let mut deps: Vec<String> = Vec::new();
        for f in &r.fields {
            if f.component == "Select" {
                if let Some(rel) = f.relation_model.as_ref().filter(|m| lookup(m).is_some()) {
                    deps.push(rel.clone());
                }
            }
            if f.name.ends_with("_id") {
                let possible = f.name.replace("_id", "").replace('_', "");
                for (model, _) in &map {
                    if class_basename(model).to_lowercase() == possible {
                        deps.push(model.to_string());
                    }
                }
            }
        }
        let mut unique: Vec<String> = Vec::new();
        for d in deps {
            if !unique.contains(&d) {
                unique.push(d);
            }
        }
        unique
    };

    fn visit<'a>(
        model: &str,
        lookup: &dyn Fn(&str) -> Option<&'a Resource>,
        deps: &dyn Fn(&Resource) -> Vec<String>,
        visited: &mut Vec<String>,
        sorted: &mut Vec<&'a Resource>,
    ) {
        if visited.iter().any(|v| v == model) {
            return;
        }
        visited.push(model.to_string());
        if let Some(r) = lookup(model) {
            for d in deps(r) {
                visit(&d, lookup, deps, visited, sorted);
            }
            sorted.push(r);
        }
    }

    let mut visited = Vec::new();
    let mut sorted = Vec::new();
    for (model, _) in &map {
        visit(model, &lookup, &deps, &mut visited, &mut sorted);
    }
    sorted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, component: &str, relation: Option<&str>) -> Field {
        Field {
            name: name.into(),
            component: component.into(),
            is_numeric: false,
            relation_model: relation.map(Into::into),
            options: None,
            options_unresolved: false,
        }
    }

    #[test]
    fn orders_resources_after_their_foreign_keys() {
        let post = Resource {
            model: "App\\Models\\Post".into(),
            model_short: "Post".into(),
            fields: vec![field(
                "category_id",
                "Select",
                Some("App\\Models\\Category"),
            )],
        };
        let category = Resource {
            model: "App\\Models\\Category".into(),
            model_short: "Category".into(),
            fields: vec![],
        };
        let list = [post, category];
        let names: Vec<&str> = order_by_dependency(&list)
            .iter()
            .map(|r| r.model_short.as_str())
            .collect();
        assert_eq!(names, ["Category", "Post"]);
    }

    #[test]
    fn maps_fields_to_faker() {
        let mut w = Vec::new();
        let mut opt = field("status", "Select", None);
        opt.options = Some(vec![
            ("draft".into(), "Draft".into()),
            ("live".into(), "Live".into()),
        ]);
        assert_eq!(
            faker(&opt, &mut w).unwrap(),
            "$this->faker->randomElement(['draft', 'live'])"
        );
        assert_eq!(
            faker(
                &field("category_id", "Select", Some("App\\Models\\Category")),
                &mut w
            )
            .unwrap(),
            "\\App\\Models\\Category::factory()"
        );
        assert_eq!(
            faker(&field("contact_email", "TextInput", None), &mut w).unwrap(),
            "$this->faker->safeEmail()"
        );
        assert!(faker(&field("avatar", "FileUpload", None), &mut w).is_none());
        let mut unresolved = field("kind", "Select", None);
        unresolved.options_unresolved = true;
        faker(&unresolved, &mut w);
        assert_eq!(w.len(), 1);
        assert_eq!(
            attributes_array(&[
                ("a".into(), Value::from("x")),
                ("b".into(), Value::from(true)),
                ("c".into(), Value::from(1)),
                ("d".into(), Value::Null)
            ]),
            "['a' => 'x', 'b' => true, 'c' => 1, 'd' => null]"
        );
    }
}
