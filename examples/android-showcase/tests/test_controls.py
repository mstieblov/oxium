"""Controls & Forms POM tests verifying Compose semantics, overlays, and scrolling."""

from __future__ import annotations

from oxium import expect

from pages import ControlsPage


def test_form_validation_error_and_success_flow(controls_page: ControlsPage) -> None:
    controls_page.open()

    # Invalid email triggers error state
    controls_page.fill_credentials("not-an-email", "secret123").submit_validation()
    expect(controls_page.form_status).to_contain_text("Invalid email")

    # Valid email + short password triggers password error
    controls_page.fill_credentials("qa@oxium.dev", "123").submit_validation()
    expect(controls_page.form_status).to_contain_text("Password too short")

    # Valid credentials without accepting terms triggers terms error
    controls_page.fill_credentials("qa@oxium.dev", "secret123").submit_validation()
    expect(controls_page.form_status).to_contain_text("Accept terms")

    # Accept terms, pick tier & environment, toggle switch -> VALID
    expect(controls_page.terms_checkbox).not_to_be_checked()
    controls_page.accept_terms()
    expect(controls_page.terms_checkbox).to_be_checked()

    expect(controls_page.feature_flag_switch).not_to_be_checked()
    controls_page.toggle_feature_flag()
    expect(controls_page.feature_flag_switch).to_be_checked()

    controls_page.select_tier("pro")
    controls_page.select_environment("production")
    controls_page.submit_validation()
    expect(controls_page.form_status).to_contain_text("VALID: qa@oxium.dev (pro/production)")


def test_dialog_bottom_sheet_and_snackbar_overlays(controls_page: ControlsPage) -> None:
    controls_page.open()

    controls_page.open_dialog_and_confirm()
    expect(controls_page.dialog_result).to_have_text("Dialog: confirmed")

    controls_page.open_dialog_and_cancel()
    expect(controls_page.dialog_result).to_have_text("Dialog: cancelled")

    controls_page.open_sheet_and_choose("alpha")
    expect(controls_page.sheet_result).to_have_text("Sheet: alpha")

    controls_page.trigger_snackbar()
    expect(controls_page.app.text("Oxium snackbar fired!")).to_be_visible()


def test_scroll_until_visible_reaches_deep_catalog_item(controls_page: ControlsPage) -> None:
    controls_page.open()
    controls_page.scroll_to_catalog_item(15, max_swipes=10)
    expect(controls_page.app.id("catalog_item_15")).to_be_visible()
