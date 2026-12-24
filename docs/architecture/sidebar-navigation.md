# Sidebar and navigation ownership

CCResDoc uses the public navigation surface of `@takazudo/zudo-doc` (version in
`scripts/lib/toolchain-contract.mjs`). The package owns sidebar rendering,
filtering, persisted disclosure state, soft-navigation active state, mobile and
desktop toggles, theme controls, smart path wrapping, and tree connector
geometry. CCResDoc keeps no local copies of those implementations and needs no
generated-category adapter: the package `site-schema`, `nav-scope` and
`sidebar-utils` contracts represent the generated resource hierarchy directly.

`app/test/navigation-islands.test.tsx` imports the public entry points (not
package internals), exercises their DOM behavior in happy-dom, and verifies
duplicate-safe lifecycle cleanup.

## Accessibility contract and upstream deviation

The package exposes the sidebar as native links and disclosure buttons in the
normal tab order, with `aria-current`, `aria-expanded` and descriptive labels.
This is an accessible disclosure/link pattern, not the WAI-ARIA tree pattern:
the islands emit no `role="tree"` / `role="treeitem"`, use no roving tabindex,
and handle no Arrow/Home/End keys at the tree level. CCResDoc once kept a mirror
that implemented the tree pattern; it was removed because keeping its rendering
and keyboard state machine would fork the upstream component. The DOM test
records the difference, so an upstream change gets an explicit review.

Gaps belong upstream, not in a host wrapper. While the mobile drawer is open,
Escape closes it and returns focus to the toggle; focus restoration after a
navigation-driven close is not part of the public contract.

## Browser verification handoff

The manager's browser pass checks light and dark modes at desktop 1440x900 and
narrow 390x844:

- tab through sidebar links, disclosure buttons, theme toggle, and mobile menu;
- confirm visible focus rings and native Enter/Space activation;
- filter the tree, navigate without a reload, and confirm the active path and
  open category follow the destination;
- close and reopen categories, reload, and confirm persisted open state;
- open the mobile drawer, confirm background scrolling is locked and the closed
  drawer is inert, then navigate and confirm it closes;
- resize/toggle the desktop sidebar and confirm connector lines remain aligned;
- inspect long generated resource paths for smart wrapping and verify the page
  has no horizontal overflow.

Viewport, focus and overflow checks are browser-only; happy-dom does not perform
layout or native keyboard activation.
