"""Page Object for the Controls & Forms tab."""

from __future__ import annotations

from oxium import expect

from .base_page import BasePage


class ControlsPage(BasePage):
    def open(self) -> ControlsPage:
        self.go_to_controls()
        return self

    def fill_credentials(self, email: str, password: str) -> ControlsPage:
        self.app.id("email_input").type_text(email)
        self.app.id("password_input").type_text(password)
        return self

    def toggle_feature_flag(self) -> ControlsPage:
        self.app.id("feature_flag_switch").tap()
        return self

    def accept_terms(self) -> ControlsPage:
        self.app.id("terms_checkbox").tap()
        return self

    def select_tier(self, tier: str) -> ControlsPage:
        self.app.id(f"tier_radio_{tier}").tap()
        return self

    def toggle_chip(self, name: str) -> ControlsPage:
        self.app.id(f"chip_{name}").tap()
        return self

    def select_environment(self, env: str) -> ControlsPage:
        self.app.id("env_dropdown_trigger").tap()
        self.app.id(f"env_dropdown_option_{env}").tap()
        return self

    def submit_validation(self) -> ControlsPage:
        self.app.id("validate_form_btn").tap()
        self.refresh()
        return self

    def open_dialog_and_confirm(self) -> ControlsPage:
        self.scroll_to("open_dialog_btn", max_swipes=5, dy=-600)
        self.app.id("open_dialog_btn").tap()
        self.refresh()
        expect(self.app.id("dialog_title")).to_be_visible()
        self.app.id("dialog_confirm_btn").tap()
        self.refresh()
        return self

    def open_dialog_and_cancel(self) -> ControlsPage:
        self.scroll_to("open_dialog_btn", max_swipes=5, dy=-600)
        self.app.id("open_dialog_btn").tap()
        self.refresh()
        expect(self.app.id("dialog_title")).to_be_visible()
        self.app.id("dialog_cancel_btn").tap()
        self.refresh()
        return self

    def open_sheet_and_choose(self, option: str) -> ControlsPage:
        self.scroll_to("open_sheet_btn", max_swipes=5, dy=-600)
        self.app.id("open_sheet_btn").tap()
        self.refresh()
        expect(self.app.id(f"sheet_item_{option}")).to_be_visible()
        self.app.id(f"sheet_item_{option}").tap()
        self.refresh()
        return self

    def trigger_snackbar(self) -> ControlsPage:
        self.scroll_to("show_snackbar_btn", max_swipes=5, dy=-600)
        self.app.id("show_snackbar_btn").tap()
        self.refresh()
        return self

    def scroll_to_catalog_item(self, index: int, *, max_swipes: int = 8) -> ControlsPage:
        self.scroll_to(f"catalog_item_{index}", max_swipes=max_swipes, dy=-700)
        return self

    @property
    def form_status(self):
        return self.app.id("form_status_banner")

    @property
    def feature_flag_switch(self):
        return self.app.id("feature_flag_switch")

    @property
    def terms_checkbox(self):
        return self.app.id("terms_checkbox")

    @property
    def dialog_result(self):
        return self.app.id("dialog_result_label")

    @property
    def sheet_result(self):
        return self.app.id("sheet_result_label")
