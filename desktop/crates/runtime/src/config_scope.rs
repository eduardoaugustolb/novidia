use std::path::{Component, Path, PathBuf};

use ivvo_skill::{SkillCatalog, SkillManager, SkillManagerConfig, SkillRoot, SkillScope};

pub(crate) fn roots(home: &Path, workspace: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(user_home) = standard_user_home(home) {
        roots.extend([user_home.join(".agents"), ivvo_paths::dot_dir(&user_home)]);
    } else {
        roots.push(home.with_file_name(".agents"));
    }
    roots.extend([
        home.to_path_buf(),
        workspace.join(".agents"),
        ivvo_paths::dot_dir(workspace),
    ]);
    let mut seen = std::collections::HashSet::new();
    roots.retain(|root| seen.insert(root.clone()));
    roots
}

fn standard_user_home(home: &Path) -> Option<PathBuf> {
    let user_home = PathBuf::from(std::env::var_os("HOME").filter(|path| !path.is_empty())?);
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .filter(|path| !path.is_empty())
        .map_or_else(|| user_home.join(".local/state"), PathBuf::from);
    (home == ivvo_paths::dot_dir(&user_home) || home == ivvo_paths::state_dir(&state_home)).then_some(user_home)
}

pub(crate) async fn skills(home: &Path, workspace: &Path) -> ivvo_skill::Result<SkillCatalog> {
    let mut directories = Vec::new();
    if let Some(user_home) = standard_user_home(home) {
        directories.push(SkillRoot {
            path: user_home.join(".dsh/skills"),
            scope: SkillScope::Global,
        });
    }
    let project_roots = [workspace.join(".agents"), ivvo_paths::dot_dir(workspace)];
    let (project, global): (Vec<_>, Vec<_>) = roots(home, workspace)
        .into_iter()
        .partition(|root| project_roots.contains(root));
    directories.extend(global.into_iter().map(|root| SkillRoot {
        path: root.join("skills"),
        scope: SkillScope::Global,
    }));
    directories.push(SkillRoot {
        path: workspace.join(".dsh/skills"),
        scope: SkillScope::Project,
    });
    directories.extend(project.into_iter().map(|root| SkillRoot {
        path: root.join("skills"),
        scope: SkillScope::Project,
    }));
    SkillManager::new(SkillManagerConfig::new(None, None, Vec::new()))
        .with_roots(directories)
        .refresh()
        .await
}

fn tokens(text: &str, marker: char) -> impl Iterator<Item = &str> {
    let mut next = 0;
    text.match_indices(['@', '$'])
        .filter_map(move |(index, symbol)| {
            if index < next || (index != 0 && !text[..index].ends_with(char::is_whitespace)) {
                return None;
            }
            let suffix = &text[index + symbol.len()..];
            let token = if let Some(quoted) = suffix.strip_prefix('"') {
                let end = quoted.find('"');
                next = end.map_or(text.len(), |end| index + symbol.len() + end + 2);
                &quoted[..end?]
            } else {
                suffix
                    .split_whitespace()
                    .next()
                    .filter(|token| suffix.starts_with(token))?
            };
            (symbol.starts_with(marker) && !token.is_empty()).then_some(token)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_file_mentions_do_not_activate_nested_tokens_or_escape_the_workspace() {
        let text =
            r#"Use @"a $internal @private.md file.md" and $review, @../outside.md @/etc/passwd"#;
        assert_eq!(
            mentioned_files(text).collect::<Vec<_>>(),
            ["a $internal @private.md file.md"],
        );
        assert_eq!(mentioned_skills(text), ["review"]);
    }
}

pub(crate) fn mentioned_files(text: &str) -> impl Iterator<Item = &str> {
    tokens(text, '@').filter(|token| {
        Path::new(token)
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
    })
}

pub(crate) fn mentioned_skills(text: &str) -> Vec<&str> {
    let direct = text
        .trim_start()
        .strip_prefix("/skill:")
        .and_then(|invocation| invocation.split_whitespace().next());
    let mut seen = std::collections::HashSet::new();
    direct
        .into_iter()
        .chain(
            tokens(text, '$').map(|token| token.trim_end_matches([',', '.', ':', ';', '!', '?'])),
        )
        .filter(|name| seen.insert(*name))
        .collect()
}
