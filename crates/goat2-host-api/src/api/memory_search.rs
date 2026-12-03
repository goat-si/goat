use super::MemorySearchArgs;
use serde::Deserialize;

// v1 packages/contracts/src/memory.ts:150-164, environment.ts:444-447.
#[derive(Deserialize)]
#[serde(untagged)]
enum SearchScope {
    Simple(goat2_contracts::MemoryScope),
    Object(SearchScopeObject),
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum SearchScopeObject {
    User,
    Project {
        project_key: SearchProjectKey,
    },
    Thread {
        thread: SearchThreadRef,
        project_key: Option<SearchProjectKey>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SearchProjectKey {
    Simple(String),
    Object(SearchProjectKeyObject),
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum SearchProjectKeyObject {
    Repository { grouping_key: String },
    Explicit { shared_project_id: String },
}

impl SearchProjectKey {
    fn into_key(self) -> String {
        match self {
            Self::Simple(key) => key,
            Self::Object(SearchProjectKeyObject::Repository { grouping_key }) => grouping_key,
            Self::Object(SearchProjectKeyObject::Explicit { shared_project_id }) => {
                shared_project_id
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum SearchThreadRef {
    Simple(String),
    Scoped {
        #[serde(rename = "environmentId")]
        environment_id: String,
        #[serde(rename = "threadId")]
        thread_id: String,
    },
}

impl<'de> Deserialize<'de> for MemorySearchArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Input {
            query: String,
            scope: Option<SearchScope>,
            project_key: Option<String>,
            thread_id: Option<String>,
            limit: Option<u32>,
        }
        let mut input = Input::deserialize(deserializer)?;
        let mut environment_id = None;
        let scope = match input.scope {
            None => None,
            Some(SearchScope::Simple(scope)) => Some(scope),
            Some(SearchScope::Object(object)) => {
                let (scope, project, thread) = match object {
                    SearchScopeObject::User => (goat2_contracts::MemoryScope::User, None, None),
                    SearchScopeObject::Project { project_key } => (
                        goat2_contracts::MemoryScope::Project,
                        Some(project_key.into_key()),
                        None,
                    ),
                    SearchScopeObject::Thread {
                        thread,
                        project_key,
                    } => {
                        let thread = match thread {
                            SearchThreadRef::Simple(id) => id,
                            SearchThreadRef::Scoped {
                                environment_id: env,
                                thread_id,
                            } => {
                                environment_id = Some(env);
                                thread_id
                            }
                        };
                        (
                            goat2_contracts::MemoryScope::Thread,
                            project_key.map(SearchProjectKey::into_key),
                            Some(thread),
                        )
                    }
                };
                if project
                    .as_ref()
                    .zip(input.project_key.as_ref())
                    .is_some_and(|(a, b)| a != b)
                    || thread
                        .as_ref()
                        .zip(input.thread_id.as_ref())
                        .is_some_and(|(a, b)| a != b)
                {
                    return Err(serde::de::Error::custom("conflicting scope filters"));
                }
                input.project_key = project.or(input.project_key);
                input.thread_id = thread.or(input.thread_id);
                Some(scope)
            }
        };
        Ok(Self {
            query: input.query,
            scope,
            project_key: input.project_key,
            thread_id: input.thread_id,
            limit: input.limit,
            scope_environment_id: environment_id,
        })
    }
}
