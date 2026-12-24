import { describe, expect, it } from "vitest";

import { isSettingsSearchShortcut } from "./SettingsSidebar";

function shortcutEvent(el: Element, shiftKey = false): KeyboardEvent {
  return {
    ctrlKey: true,
    shiftKey,
    altKey: false,
    metaKey: false,
    key: "f",
    target: el,
  } as unknown as KeyboardEvent;
}

function element(html: string): Element {
  const host = document.createElement("div");
  host.innerHTML = html;
  return host.firstElementChild as Element;
}

describe("isSettingsSearchShortcut", () => {
  it.each([
    ["checkbox input", '<input type="checkbox" />'],
    ["range input", '<input type="range" />'],
    ["button", "<button type=\"button\">Sort</button>"],
    ["plain div", "<div>Label</div>"],
  ])("returns true when focus is on a %s", (_label, html) => {
    expect(isSettingsSearchShortcut(shortcutEvent(element(html)))).toBe(true);
  });

  it.each([
    ["text input", '<input type="text" />'],
    ["search input", '<input type="search" />'],
    ["input with no type", "<input />"],
    ["textarea", "<textarea></textarea>"],
    ["contenteditable div", '<div contenteditable="true">Note</div>'],
  ])("returns false when focus is in a %s", (_label, html) => {
    expect(isSettingsSearchShortcut(shortcutEvent(element(html)))).toBe(false);
  });

  it("returns false when Shift is held on a checkbox target", () => {
    const el = element('<input type="checkbox" />');
    expect(isSettingsSearchShortcut(shortcutEvent(el, true))).toBe(false);
  });
});
