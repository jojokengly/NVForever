-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Add definitions here. The editor adds a separate script to the exported copy.
function on_init()
    assert(content.define_world_object({
        key = "studio-block",
        name = "Studio block",
        kind = "static",
        model = "procedural:box",
    }))
end
