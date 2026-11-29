use std::path::PathBuf;

use crate::task::Task;

// what `${...}` variables expand to, from the window and the focused editor
#[derive(Clone, Debug, Default)]
pub struct VarContext {
    pub file: Option<PathBuf>,
    pub root: Option<PathBuf>,
    // 1 based line of the cursor
    pub line: Option<usize>,
    pub selected_text: Option<String>,
}

// expands `${file}`, `${fileDirname}`, `${relativeFile}`, `${root}`, `${line}`,
// `${selectedText}` and `${env:NAME}`, an unknown name or a missing value is an error
pub fn expand(
    text: &str,
    ctx: &VarContext,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            // not a variable, keep it as written
            out.push_str(&rest[start..]);
            return Ok(out);
        };
        out.push_str(&value(&after[..end], ctx, env)?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn value(
    name: &str,
    ctx: &VarContext,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let need = |v: Option<String>, what: &str| v.ok_or(format!("${{{name}}} needs {what}"));
    let path = |p: &std::path::Path| p.to_string_lossy().into_owned();
    if let Some(var) = name.strip_prefix("env:") {
        return Ok(env(var).unwrap_or_default());
    }
    match name {
        "file" => need(ctx.file.as_deref().map(path), "a focused file"),
        "fileDirname" => need(
            ctx.file
                .as_deref()
                .and_then(|f| f.parent())
                .map(|p| p.to_string_lossy().into_owned()),
            "a focused file",
        ),
        "relativeFile" => {
            let file = ctx.file.as_deref();
            let rel = match (file, ctx.root.as_deref()) {
                (Some(f), Some(r)) => f.strip_prefix(r).ok().map(path),
                _ => None,
            };
            need(rel.or_else(|| file.map(path)), "a focused file")
        }
        "root" => need(ctx.root.as_deref().map(path), "an open folder"),
        "line" => need(ctx.line.map(|l| l.to_string()), "a focused editor"),
        "selectedText" => need(ctx.selected_text.clone(), "selected text"),
        _ => Err(format!("unknown variable ${{{name}}}")),
    }
}

// the task with variables expanded in command, arguments, cwd and environment values
pub fn expand_task(
    task: &Task,
    ctx: &VarContext,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Task, String> {
    let mut out = task.clone();
    out.command = expand(&task.command, ctx, env)?;
    out.args = task
        .args
        .iter()
        .map(|a| expand(a, ctx, env))
        .collect::<Result<_, _>>()?;
    out.cwd = task
        .cwd
        .as_deref()
        .map(|c| expand(c, ctx, env))
        .transpose()?;
    out.env = task
        .env
        .iter()
        .map(|(k, v)| Ok((k.clone(), expand(v, ctx, env)?)))
        .collect::<Result<_, String>>()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> VarContext {
        VarContext {
            file: Some("/r/src/a.rs".into()),
            root: Some("/r".into()),
            line: Some(7),
            selected_text: Some("sel".into()),
        }
    }

    fn env(name: &str) -> Option<String> {
        (name == "HOME").then(|| "/home/me".to_string())
    }

    #[test]
    fn expands_every_variable() {
        let out = expand(
            "${file}|${fileDirname}|${relativeFile}|${root}|${line}|${selectedText}|${env:HOME}",
            &ctx(),
            &env,
        )
        .unwrap();
        assert_eq!(out, "/r/src/a.rs|/r/src|src/a.rs|/r|7|sel|/home/me");
    }

    #[test]
    fn missing_env_is_empty_and_text_is_kept() {
        assert_eq!(expand("a${env:NOPE}b", &ctx(), &env).unwrap(), "ab");
        assert_eq!(
            expand("plain $x {y}", &ctx(), &env).unwrap(),
            "plain $x {y}"
        );
        assert_eq!(expand("open ${", &ctx(), &env).unwrap(), "open ${");
    }

    #[test]
    fn errors_name_the_variable() {
        let empty = VarContext::default();
        assert!(
            expand("${file}", &empty, &env)
                .unwrap_err()
                .contains("${file}")
        );
        assert!(
            expand("${nope}", &ctx(), &env)
                .unwrap_err()
                .contains("unknown")
        );
    }

    #[test]
    fn tasks_expand_in_every_field() {
        let mut task = Task::new(
            "t",
            crate::Source::User,
            crate::Matcher::None,
            "run",
            &["${file}"],
        );
        task.cwd = Some("${fileDirname}".into());
        task.env = vec![("F".into(), "${line}".into())];
        let out = expand_task(&task, &ctx(), &env).unwrap();
        assert_eq!(out.args, ["/r/src/a.rs"]);
        assert_eq!(out.cwd.as_deref(), Some("/r/src"));
        assert_eq!(out.env, [("F".to_string(), "7".to_string())]);
    }
}
