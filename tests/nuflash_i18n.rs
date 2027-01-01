use super::*;
use std::collections::HashSet;

#[test]
fn contains_exact_44_unique_locales_with_native_names() {
    assert_eq!(SUPPORTED_LANGUAGES.len(), 44);
    assert_eq!(LANGUAGE_NAMES.len(), 44);
    let unique: HashSet<_> = SUPPORTED_LANGUAGES.iter().copied().collect();
    assert_eq!(unique.len(), 44);
    for code in SUPPORTED_LANGUAGES {
        let native = language_native_name(code);
        assert!(!native.is_empty(), "empty native name for {code}");
        let s = strings(code);
        assert!(!s.nav_flash.is_empty());
        assert!(!s.tip_device.is_empty());
        assert!(!s.tip_firmware.is_empty());
        assert!(!s.tip_baud_rate.is_empty());
        assert!(!s.about_disclaimer.is_empty());
    }
}

#[test]
fn primary_locales_do_not_leak_english_tips_or_themes() {
    for code in ["de", "es", "fr", "ja", "ar"] {
        let s = strings(code);
        assert_ne!(
            s.tip_device, EN.tip_device,
            "tip_device untranslated for {code}"
        );
        assert_ne!(
            s.tip_baud_rate, EN.tip_baud_rate,
            "tip_baud_rate untranslated for {code}"
        );
        assert_ne!(
            s.theme_light, EN.theme_light,
            "theme_light untranslated for {code}"
        );
        assert_ne!(
            s.theme_dark, EN.theme_dark,
            "theme_dark untranslated for {code}"
        );
    }
}

#[test]
fn all_44_locales_translate_ui_and_extra_fields_without_english_fallback() {
    for code in SUPPORTED_LANGUAGES {
        if code == "en" {
            continue;
        }
        let s = strings(code);
        let ui_checks = [
            ("nav_debug", s.nav_debug, EN.nav_debug),
            ("nav_settings", s.nav_settings, EN.nav_settings),
            ("nav_about", s.nav_about, EN.nav_about),
            ("warning_title", s.warning_title, EN.warning_title),
            ("warning_body", s.warning_body, EN.warning_body),
            ("risk_acknowledge", s.risk_acknowledge, EN.risk_acknowledge),
            ("action_flash", s.action_flash, EN.action_flash),
            ("action_backup", s.action_backup, EN.action_backup),
            ("action_identify", s.action_identify, EN.action_identify),
            (
                "backup_readonly_note",
                s.backup_readonly_note,
                EN.backup_readonly_note,
            ),
            (
                "action_refresh_ports",
                s.action_refresh_ports,
                EN.action_refresh_ports,
            ),
            (
                "action_choose_file",
                s.action_choose_file,
                EN.action_choose_file,
            ),
            ("label_device", s.label_device, EN.label_device),
            ("label_language", s.label_language, EN.label_language),
            ("theme_light", s.theme_light, EN.theme_light),
            ("theme_dark", s.theme_dark, EN.theme_dark),
            ("tip_device", s.tip_device, EN.tip_device),
            ("tip_firmware", s.tip_firmware, EN.tip_firmware),
            ("tip_baud_rate", s.tip_baud_rate, EN.tip_baud_rate),
            ("tip_risk", s.tip_risk, EN.tip_risk),
            ("backup_desc", s.backup_desc, EN.backup_desc),
            ("debug_desc", s.debug_desc, EN.debug_desc),
            ("about_disclaimer", s.about_disclaimer, EN.about_disclaimer),
            (
                "flash_unverified_note",
                s.flash_unverified_note,
                EN.flash_unverified_note,
            ),
            (
                "flash_confirm_title",
                s.flash_confirm_title,
                EN.flash_confirm_title,
            ),
            (
                "flash_backup_required",
                s.flash_backup_required,
                EN.flash_backup_required,
            ),
            (
                "action_select_backup",
                s.action_select_backup,
                EN.action_select_backup,
            ),
            ("action_cancel", s.action_cancel, EN.action_cancel),
            (
                "label_verify_only",
                s.label_verify_only,
                EN.label_verify_only,
            ),
            ("label_erase_all", s.label_erase_all, EN.label_erase_all),
            (
                "label_verify_after_write",
                s.label_verify_after_write,
                EN.label_verify_after_write,
            ),
            (
                "label_repair_partitions",
                s.label_repair_partitions,
                EN.label_repair_partitions,
            ),
            (
                "backup_scope_label",
                s.backup_scope_label,
                EN.backup_scope_label,
            ),
            (
                "backup_scope_full",
                s.backup_scope_full,
                EN.backup_scope_full,
            ),
            (
                "backup_scope_partitions",
                s.backup_scope_partitions,
                EN.backup_scope_partitions,
            ),
            (
                "backup_scope_app0",
                s.backup_scope_app0,
                EN.backup_scope_app0,
            ),
            ("nav_corpus", s.nav_corpus, EN.nav_corpus),
        ];
        for (field, actual, en) in ui_checks {
            assert_ne!(actual, en, "{field} untranslated for {code}");
        }

        let extra = extra_strings(code);
        let extra_checks = [
            ("col_size", extra.col_size, EXTRA_EN.col_size),
            ("col_purpose", extra.col_purpose, EXTRA_EN.col_purpose),
            (
                "segment_offset_preview",
                extra.segment_offset_preview,
                EXTRA_EN.segment_offset_preview,
            ),
            (
                "reference_partition_map",
                extra.reference_partition_map,
                EXTRA_EN.reference_partition_map,
            ),
            (
                "note_extended_fonts",
                extra.note_extended_fonts,
                EXTRA_EN.note_extended_fonts,
            ),
            (
                "settings_language_hint",
                extra.settings_language_hint,
                EXTRA_EN.settings_language_hint,
            ),
            ("app_language", extra.app_language, EXTRA_EN.app_language),
            (
                "appearance_theme",
                extra.appearance_theme,
                EXTRA_EN.appearance_theme,
            ),
            (
                "appearance_hint",
                extra.appearance_hint,
                EXTRA_EN.appearance_hint,
            ),
            (
                "flashing_behavior",
                extra.flashing_behavior,
                EXTRA_EN.flashing_behavior,
            ),
            ("action_apply", extra.action_apply, EXTRA_EN.action_apply),
            (
                "action_save_default",
                extra.action_save_default,
                EXTRA_EN.action_save_default,
            ),
            (
                "action_reset_defaults",
                extra.action_reset_defaults,
                EXTRA_EN.action_reset_defaults,
            ),
            ("action_close", extra.action_close, EXTRA_EN.action_close),
            (
                "mandatory_on_hardware",
                extra.mandatory_on_hardware,
                EXTRA_EN.mandatory_on_hardware,
            ),
            ("backup_first", extra.backup_first, EXTRA_EN.backup_first),
            ("flash_title", extra.flash_title, EXTRA_EN.flash_title),
            (
                "flash_subtitle",
                extra.flash_subtitle,
                EXTRA_EN.flash_subtitle,
            ),
            (
                "local_bin_title",
                extra.local_bin_title,
                EXTRA_EN.local_bin_title,
            ),
            (
                "local_bin_hint",
                extra.local_bin_hint,
                EXTRA_EN.local_bin_hint,
            ),
            (
                "verified_backup_attached",
                extra.verified_backup_attached,
                EXTRA_EN.verified_backup_attached,
            ),
            ("no_port", extra.no_port, EXTRA_EN.no_port),
            ("source_spec", extra.source_spec, EXTRA_EN.source_spec),
            (
                "source_spec_local",
                extra.source_spec_local,
                EXTRA_EN.source_spec_local,
            ),
            (
                "source_spec_merged",
                extra.source_spec_merged,
                EXTRA_EN.source_spec_merged,
            ),
            ("flash_output", extra.flash_output, EXTRA_EN.flash_output),
            (
                "ready_to_confirm",
                extra.ready_to_confirm,
                EXTRA_EN.ready_to_confirm,
            ),
            (
                "action_restore_backup",
                extra.action_restore_backup,
                EXTRA_EN.action_restore_backup,
            ),
            (
                "restore_warning",
                extra.restore_warning,
                EXTRA_EN.restore_warning,
            ),
            (
                "do_not_unplug_writing",
                extra.do_not_unplug_writing,
                EXTRA_EN.do_not_unplug_writing,
            ),
            (
                "backup_secrets_warning",
                extra.backup_secrets_warning,
                EXTRA_EN.backup_secrets_warning,
            ),
            (
                "copy_diagnostics",
                extra.copy_diagnostics,
                EXTRA_EN.copy_diagnostics,
            ),
            (
                "interrupted_session_notice",
                extra.interrupted_session_notice,
                EXTRA_EN.interrupted_session_notice,
            ),
            (
                "coverage_untouched_note",
                extra.coverage_untouched_note,
                EXTRA_EN.coverage_untouched_note,
            ),
        ];
        for (field, actual, en) in extra_checks {
            assert_ne!(actual, en, "{field} untranslated for {code}");
        }
    }
}

#[test]
fn identifies_rtl_and_bcp47_subtags_case_insensitively() {
    assert!(is_rtl("ar"));
    assert!(is_rtl("AR-SA"));
    assert!(is_rtl("he_IL"));
    assert!(is_rtl("fa-IR"));
    assert!(!is_rtl("en"));
    assert!(!is_rtl("de-DE"));
}

#[test]
fn strings_localize_and_fallback_cleanly() {
    assert_eq!(strings("de-AT").nav_flash, "Flashen");
    assert_eq!(strings("zh-TW").nav_flash, "刷寫");
    assert_eq!(strings("zh-CN").nav_flash, "刷写");
    assert_eq!(strings("unknown").nav_flash, "Flash");
    assert!(requires_extended_font_fallback("zh-CN"));
    assert!(!requires_extended_font_fallback("en"));
    assert_eq!(strings("zh-Hant").nav_flash, "刷寫");
    assert_eq!(strings("zh-HK").nav_flash, "刷寫");
    assert_eq!(strings("nb-NO").nav_settings, "Innstillinger");
    assert_eq!(strings("nn").nav_settings, "Innstillinger");
    assert_eq!(language_native_name("ar-SA"), "العربية");
    assert_eq!(language_native_name("zh-Hant"), "繁體中文");
    assert_eq!(language_native_name("nb-NO"), "Norsk");
}

#[test]
fn primary_subtag_and_extended_font_fallback_cover_all_scripts() {
    assert_eq!(primary_subtag("ar-SA"), "ar");
    assert_eq!(primary_subtag("zh_Hant"), "zh");
    assert_eq!(primary_subtag("  DE-AT  "), "de");
    assert_eq!(primary_subtag(""), "");

    for code in [
        "ar", "he", "fa", "hi", "bn", "th", "zh-CN", "zh-TW", "ja", "ko",
    ] {
        assert!(
            requires_extended_font_fallback(code),
            "expected extended fallback for {code}"
        );
    }
    for code in ["en", "de-DE", "fr", "pl", "uk", "ru", "el"] {
        assert!(
            !requires_extended_font_fallback(code),
            "unexpected extended fallback for {code}"
        );
    }
}
