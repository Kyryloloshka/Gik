use crate::cli::ModAction;
use crate::core::mods::{
    disable_languages, enable_languages, find_mod_binary, get_enabled_languages,
    get_merge_ast_version, is_merge_ast_installed, reset_languages, uninstall_merge_ast,
    MERGE_AST_MOD_NAME, SUPPORTED_LANGUAGES,
};
use crate::error::{GikError, Result};
use colored::Colorize;

pub fn mod_cmd(action: Option<ModAction>) -> Result<()> {
    match action {
        None | Some(ModAction::List) => list_mods()?,
        Some(ModAction::Install { name }) => {
            if name == MERGE_AST_MOD_NAME {
                crate::core::mods::install_merge_ast()?;
            } else {
                return Err(GikError::NotFound(format!(
                    "Unknown mod: '{}'. Available mods: {}",
                    name, MERGE_AST_MOD_NAME
                )));
            }
        }
        Some(ModAction::Uninstall { name }) => {
            if name == MERGE_AST_MOD_NAME {
                uninstall_merge_ast()?;
            } else {
                return Err(GikError::NotFound(format!("Unknown mod: '{}'", name)));
            }
        }
        Some(ModAction::MergeAst {
            enable,
            disable,
            reset,
        }) => {
            handle_merge_ast_config(enable, disable, reset)?;
        }
    }
    Ok(())
}

fn list_mods() -> Result<()> {
    println!("{}", "=== Gik Mods ===".bold());

    let is_installed = is_merge_ast_installed();
    let status_str = if is_installed {
        "[Installed]".green().bold()
    } else {
        "[Not installed]".yellow()
    };

    println!("\n{} {}", MERGE_AST_MOD_NAME.cyan().bold(), status_str);
    println!("  Description: AST syntax-tree 3-way merge resolver for programming languages");

    if is_installed {
        if let Some(ver) = get_merge_ast_version() {
            println!("  Version:     {}", ver);
        }
        if let Some(bin) = find_mod_binary(MERGE_AST_MOD_NAME) {
            println!("  Binary:      {}", bin.display());
        }

        let enabled = get_enabled_languages()?;
        println!(
            "  Languages:   {} of {} enabled (run 'gik mod merge-ast' to manage)",
            enabled.len(),
            SUPPORTED_LANGUAGES.len()
        );
    } else {
        println!(
            "  Install:     run '{}' to enable syntax-level merging",
            "gik mod install merge-ast".bold()
        );
    }

    println!("");
    Ok(())
}

fn handle_merge_ast_config(
    enable: Option<String>,
    disable: Option<String>,
    reset: bool,
) -> Result<()> {
    if !is_merge_ast_installed() {
        println!(
            "{}",
            format!("Mod '{}' is not installed.", MERGE_AST_MOD_NAME).yellow().bold()
        );
        println!(
            "Run '{}' to install and activate it.",
            "gik mod install merge-ast".cyan()
        );
        return Ok(());
    }

    if reset {
        reset_languages()?;
        println!(
            "{}",
            "Reset all supported languages to enabled for AST merge.".green()
        );
        return Ok(());
    }

    let mut changed = false;

    if let Some(ens) = enable {
        let langs: Vec<String> = ens
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let enabled_now = enable_languages(&langs)?;
        println!(
            "{}",
            format!("Enabled AST merge for: {}", enabled_now.join(", ")).green()
        );
        changed = true;
    }

    if let Some(dis) = disable {
        let langs: Vec<String> = dis
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let disabled_now = disable_languages(&langs)?;
        println!(
            "{}",
            format!("Disabled AST merge for: {}", disabled_now.join(", ")).yellow()
        );
        changed = true;
    }

    if !changed {
        show_merge_ast_status()?;
    }

    Ok(())
}

fn show_merge_ast_status() -> Result<()> {
    println!("{}", "=== Mod: merge-ast ===".bold());
    if let Some(ver) = get_merge_ast_version() {
        println!("Version: {}", ver);
    }
    if let Some(bin) = find_mod_binary(MERGE_AST_MOD_NAME) {
        println!("Binary:  {}", bin.display());
    }

    let enabled = get_enabled_languages()?;
    println!("\n{}", "Supported Languages:".bold());

    for lang in SUPPORTED_LANGUAGES {
        let is_on = enabled.contains(lang.id);
        let tag = if is_on {
            "[enabled] ".green()
        } else {
            "[disabled]".dimmed()
        };
        let ext_str = lang
            .extensions
            .iter()
            .map(|e| format!(".{}", e))
            .collect::<Vec<_>>()
            .join(", ");
        println!("  {} {:<12} ({})", tag, lang.name, ext_str.dimmed());
    }

    println!("\n{}", "Commands to manage:".bold());
    println!("  gik mod merge-ast --enable <lang,lang>   (e.g. rust,python)");
    println!("  gik mod merge-ast --disable <lang,lang>  (e.g. java,csharp)");
    println!("  gik mod merge-ast --reset               (enable all)");
    println!("");

    Ok(())
}
