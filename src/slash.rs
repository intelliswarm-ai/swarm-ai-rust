//! Route user-entered slash commands before sending a message to a model.
use indexmap::IndexMap;

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

#[derive(Debug, PartialEq, Eq)]
pub struct SlashCommand<'a> {
    pub name: &'a str,
    pub args: &'a str,
    pub raw: &'a str,
}
impl<'a> SlashCommand<'a> {
    pub fn parse(raw: &'a str) -> Option<Self> {
        let body = raw.trim_start().strip_prefix('/')?;
        let (name, args) = body.split_once([' ', '\t']).unwrap_or((body, ""));
        valid_name(name).then(|| Self {
            name,
            args: args.trim_start_matches([' ', '\t']),
            raw,
        })
    }
}

type Action<'a> = dyn Fn(&str) -> Result<String, String> + 'a;
enum Handler<'a> {
    Action(Box<Action<'a>>),
    Help,
}

pub struct SlashSkill<'a> {
    name: String,
    description: String,
    handler: Handler<'a>,
}
impl<'a> SlashSkill<'a> {
    fn build(name: &str, description: &str, handler: Handler<'a>) -> Result<Self, String> {
        if !valid_name(name) {
            return Err(format!("invalid slash command name: {name}"));
        }
        if description.trim().is_empty() {
            return Err("skill description must not be blank".into());
        }
        Ok(Self {
            name: name.into(),
            description: description.into(),
            handler,
        })
    }
    pub fn new(
        name: &str,
        description: &str,
        action: impl Fn(&str) -> Result<String, String> + 'a,
    ) -> Result<Self, String> {
        Self::build(name, description, Handler::Action(Box::new(action)))
    }
    pub fn help(name: &str) -> Result<Self, String> {
        Self::build(name, "list available commands", Handler::Help)
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn description(&self) -> &str {
        &self.description
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route<'a> {
    Executed { name: &'a str, output: String },
    Unknown(&'a str),
    PassThrough(&'a str),
}

#[derive(Default)]
pub struct SlashRegistry<'a> {
    skills: IndexMap<String, SlashSkill<'a>>,
}
impl<'a> SlashRegistry<'a> {
    pub fn register(&mut self, skill: SlashSkill<'a>) -> Option<SlashSkill<'a>> {
        self.skills.insert(skill.name.clone(), skill)
    }
    pub fn register_strict(&mut self, skill: SlashSkill<'a>) -> Result<(), String> {
        if self.skills.contains_key(&skill.name) {
            return Err(format!("skill already registered: {}", skill.name));
        }
        self.register(skill);
        Ok(())
    }
    pub fn lookup(&self, name: &str) -> Option<&SlashSkill<'a>> {
        self.skills.get(name)
    }
    pub fn unregister(&mut self, name: &str) -> Option<SlashSkill<'a>> {
        self.skills.shift_remove(name)
    }
    pub fn skills(&self) -> impl ExactSizeIterator<Item = &SlashSkill<'a>> {
        self.skills.values()
    }
    pub fn help(&self) -> String {
        let Some(width) = self.skills.keys().map(String::len).max() else {
            return "No commands are registered.".into();
        };
        let mut lines = vec!["Available commands:".to_string()];
        for skill in self.skills() {
            lines.push(format!(
                "  /{:<width$}  — {}",
                skill.name, skill.description
            ));
        }
        lines.join("\n")
    }
    pub fn route<'s>(&self, input: &'s str) -> Result<Route<'s>, String> {
        let Some(cmd) = SlashCommand::parse(input) else {
            return Ok(Route::PassThrough(input));
        };
        let Some(skill) = self.lookup(cmd.name) else {
            return Ok(Route::Unknown(cmd.name));
        };
        let output = match &skill.handler {
            Handler::Action(action) => action(cmd.args)?,
            Handler::Help => self.help(),
        };
        Ok(Route::Executed {
            name: cmd.name,
            output,
        })
    }
}
