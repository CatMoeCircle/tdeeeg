//! AI 工具页「技能」小节：选择技能文件、技能目录与已发现技能开关。

use super::tools::card_head;
use super::types::{pad_card, wrapped};
use crate::settings::ai::AiExtra;
use crate::theme;
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{self, Align, Layout, Ui};

/// 技能目录行 + 技能清单。技能来自 `<数据目录>/skills`（App 在页面渲染前扫描）。
pub(super) fn skills_section(
    ui: &mut Ui,
    extra: &mut AiExtra,
    changed: &mut bool,
    commands: &mut Vec<SettingsCommand>,
) {
    kit::section_header(ui, "own.settings-misc.kills_53da139b");
    pad_card(ui, 16.0, |ui| {
        #[cfg(not(target_os = "android"))]
        {
            let dir = extra.skills_dir.clone();
            if !dir.is_empty() {
                let (rect, _) = ui.allocate_exact_size(
                    egui::Vec2::new(ui.available_width(), 20.0),
                    egui::Sense::hover(),
                );
                widgets::paint_truncated(
                    ui,
                    rect.min,
                    &dir,
                    12.0,
                    theme::text_faint(),
                    (ui.available_width() - 4.0).max(80.0),
                );
            }
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if kit::small_button(ui, "own.settings-misc.hoose_skill_files_dd4fb48b", true) {
                commands.push(SettingsCommand::AiPickSkillFiles);
            }
            if kit::small_button(ui, "own.settings-misc.escan_7b3a48e2", false) {
                commands.push(SettingsCommand::AiRefreshSkills);
            }
            #[cfg(not(target_os = "android"))]
            if kit::small_button(ui, "own.settings-misc.pen_skills_folder_a44375e0", false) {
                commands.push(SettingsCommand::AiOpenSkillsDir);
            }
        });
    });
    ui.add_space(12.0);

    if extra.skills.is_empty() {
        let text = crate::i18n::tr_owned("own.settings-misc.o_skills_yet_6386d83f");
        wrapped(ui, &text, 12.0, theme::text_faint(), 0.0);
        return;
    }

    let mut toggled: Option<(String, bool)> = None;
    for skill in &extra.skills {
        let enabled = !extra.skills_disabled.iter().any(|name| name == &skill.name);
        pad_card(ui, 12.0, |ui| {
            let (head, ctrl) = card_head(ui, &skill.name, &skill.description, false, 13.5);
            let _ = head;
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(ctrl)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            let mut on = enabled;
            let before = on;
            widgets::switch(&mut child, &mut on);
            if on != before {
                toggled = Some((skill.name.clone(), on));
            }
        });
        ui.add_space(8.0);
    }
    if let Some((name, enabled)) = toggled {
        if enabled {
            extra.skills_disabled.retain(|item| item != &name);
        } else if !extra.skills_disabled.iter().any(|item| item == &name) {
            extra.skills_disabled.push(name);
        }
        *changed = true;
    }
}
