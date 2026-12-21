"""VoxLoop platform plugin for Hermes Agent Gateway."""

from .adapter import (
    MAX_SPOKEN_CHARS,
    VoxLoopAdapter,
    apply_yaml_config,
    check_requirements,
    config_connected,
    env_enablement,
    is_connected,
    standalone_send,
    validate_config,
)

PLATFORM_HINT = (
    "You are replying aloud through VoxLoop voice synthesis. "
    "Write natural, brief spoken English or Dutch prose using contractions and '...' for natural pauses. "
    "Never use markdown formatting, code fences, tables, or bullet lists. "
    "Keep spoken answers under two to three short sentences unless the user asks for more detail."
)


def register(ctx) -> None:
    """Plugin entry point — called by the Hermes plugin system at startup."""
    ctx.register_platform(
        name="voxloop",
        label="VoxLoop",
        adapter_factory=VoxLoopAdapter,
        dashboard_description=(
            "Talk to Hermes hands-free over a VoxLoop voice server "
            "(long-poll dispatches in, spoken TTS replies and Ask cards out)."
        ),
        check_fn=check_requirements,
        validate_config=validate_config,
        is_connected=is_connected,
        config_connected_fn=config_connected,
        required_env=["VOXLOOP_SERVER_URL"],
        install_hint="pip install httpx   # already a Hermes dependency",
        env_enablement_fn=env_enablement,
        apply_yaml_config_fn=apply_yaml_config,
        cron_deliver_env_var="VOXLOOP_HOME_CHANNEL",
        standalone_sender_fn=standalone_send,
        trusted_inbound=True,
        display_tier="minimal",
        display_overrides={
            "busy_steer_ack_enabled": False,
            "suppress_warning_notifications": True,
        },
        max_message_length=MAX_SPOKEN_CHARS,
        pii_safe=True,
        emoji="🎙️",
        allow_update_command=True,
        platform_hint=PLATFORM_HINT,
    )


__all__ = ["VoxLoopAdapter", "PLATFORM_HINT", "register"]
