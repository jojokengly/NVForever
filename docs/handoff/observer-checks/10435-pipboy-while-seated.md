# What does the Pip-Boy do while the player sits?

Priority: P3
Needs: any save near a chair or a stool, the PC version; unattended runs can work, with two
screenshots.
Spec: #10435; docs/design/screen-menu.md.

What NVForever does now (`engine/nvf-play/src/pipboy.rs` `frame_for`) [design, #10435]: on
furniture the Pip-Boy's menus open at once as the full-screen menu, without the arm, because
the first-person arms are not posed there. The view stays as it was, third person too.

In the original, sit down on a chair in first person, then:

1. Press Tab. Does the Pip-Boy open at all? If so, does the arm come up as when standing
   (screenshot), and does the player stay seated under it and after it is closed?
2. Get up, go to third person, sit down again and press Tab. Does the view change to first
   person (screenshot), and is it back in third person afterwards?

Report what happens at each step.
