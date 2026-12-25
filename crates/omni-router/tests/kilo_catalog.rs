//! Kilo's catalog rows, pinned against literals and cross-checked with the
//! generated `provider-catalog.json` the dashboard serves. Kilo proxies other
//! vendors' models, so the ids carry their origin prefix and the registry
//! claims no prefix of its own.

#[test]
fn builtin_kilo_lists_forty_six_rows_at_the_published_rates() {
    let providers = omni_router::Providers::builtin();
    let kilo = providers.get("kilo").expect("provider");
    // (id, input, output, cacheRead, cacheWrite, contextWindow, maxOutputTokens)
    let expected = [
        (
            "anthropic/claude-fable-5.2",
            8.0,
            40.0,
            0.2,
            10.0,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-opus-5.6",
            4.0,
            20.0,
            0.2,
            5.0,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-opus-5.5",
            4.0,
            20.0,
            0.2,
            5.0,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-sonnet-5.6",
            2.0,
            10.0,
            0.1,
            2.5,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-sonnet-5.5",
            2.0,
            10.0,
            0.1,
            2.5,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-haiku-5.5",
            0.1,
            0.5,
            0.01,
            0.125,
            1_000_000.0,
            128_000.0,
        ),
        (
            "openai/gpt-6.3-astra",
            8.0,
            40.0,
            0.4,
            10.0,
            1_050_000.0,
            128_000.0,
        ),
        (
            "openai/gpt-6.2-sol",
            2.0,
            10.0,
            0.1,
            2.5,
            1_050_000.0,
            128_000.0,
        ),
        (
            "openai/gpt-6.1-terra",
            1.0,
            5.0,
            0.05,
            1.25,
            1_050_000.0,
            128_000.0,
        ),
        (
            "openai/gpt-6-luna",
            0.1,
            0.5,
            0.01,
            0.125,
            1_050_000.0,
            128_000.0,
        ),
        (
            "google/gemini-4-carbon",
            4.0,
            20.0,
            0.2,
            0.0,
            1_048_576.0,
            943_718.0,
        ),
        (
            "google/gemini-4-neon",
            3.0,
            15.0,
            0.15,
            0.0,
            1_048_576.0,
            943_718.0,
        ),
        (
            "google/gemini-helium",
            1.5,
            7.5,
            0.075,
            0.0,
            1_048_576.0,
            65_536.0,
        ),
        (
            "google/gemini-4-hydrogen",
            1.5,
            7.5,
            0.075,
            0.0,
            1_048_576.0,
            943_718.0,
        ),
        (
            "google/gemini-3.8-flash",
            0.75,
            3.75,
            0.075,
            0.041667,
            1_048_576.0,
            65_536.0,
        ),
        // Kilo's `top_provider` serves 770K context / 693K max output, narrower
        // than Kimi direct's 1M window.
        (
            "moonshotai/kimi-k3.1-pro",
            2.0,
            10.0,
            0.2,
            0.0,
            770_000.0,
            693_000.0,
        ),
        ("x-ai/grok-4.7", 2.0, 6.0, 0.5, 0.0, 500_000.0, 450_000.0),
        (
            "meta/muse-wonder",
            4.0,
            20.0,
            0.2,
            0.0,
            1_048_576.0,
            943_718.0,
        ),
        (
            "meta/muse-spark-1.3",
            1.25,
            4.25,
            0.15,
            0.0,
            1_048_576.0,
            943_718.0,
        ),
        (
            "meta/muse-glimmer-1.5",
            0.3,
            1.2,
            0.04,
            0.0,
            1_048_576.0,
            943_718.0,
        ),
        (
            "meta/muse-ember-1.1",
            0.07,
            0.35,
            0.002,
            0.0,
            1_048_576.0,
            943_718.0,
        ),
        (
            "anthropic/claude-fable-5",
            10.0,
            50.0,
            1.0,
            12.5,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-opus-5",
            5.0,
            25.0,
            0.5,
            6.25,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-sonnet-5",
            2.0,
            10.0,
            0.2,
            2.5,
            1_000_000.0,
            128_000.0,
        ),
        (
            "anthropic/claude-haiku-4.5",
            1.0,
            5.0,
            0.1,
            1.25,
            200_000.0,
            64_000.0,
        ),
        (
            "openai/gpt-5.6-sol",
            5.0,
            30.0,
            0.5,
            6.25,
            1_050_000.0,
            128_000.0,
        ),
        (
            "openai/gpt-5.6-terra",
            2.0,
            12.0,
            0.2,
            2.5,
            1_050_000.0,
            128_000.0,
        ),
        (
            "openai/gpt-5.6-luna",
            0.2,
            1.2,
            0.02,
            0.25,
            1_050_000.0,
            128_000.0,
        ),
        (
            "google/gemini-3.1-pro-preview",
            2.0,
            12.0,
            0.2,
            0.375,
            1_048_576.0,
            65_536.0,
        ),
        (
            "google/gemini-3.7-flash",
            0.75,
            3.75,
            0.075,
            0.041667,
            1_048_576.0,
            65_536.0,
        ),
        (
            "moonshotai/kimi-k3",
            3.0,
            15.0,
            0.3,
            3.75,
            1_048_576.0,
            943_718.0,
        ),
    ];
    assert_eq!(kilo.catalog.len(), 46);
    for (model, (id, input, output, cache_read, cache_write, context, max_output)) in
        kilo.catalog.iter().zip(expected)
    {
        assert_eq!(model.id, id);
        assert_eq!(model.pricing.input, input, "{id}");
        assert_eq!(model.pricing.output, output, "{id}");
        assert_eq!(model.pricing.cache_read, Some(cache_read), "{id}");
        assert_eq!(model.pricing.cache_write_5m, Some(cache_write), "{id}");
        assert_eq!(model.pricing.cache_write_1h, Some(cache_write), "{id}");
        assert_eq!(model.context_window, Some(context), "{id}");
        assert_eq!(model.max_output_tokens, Some(max_output), "{id}");
    }
    // The free rows are priced at zero, not left unpriced: a zero rate is a
    // fact about the model, an absent one would read as "unknown".
    for (free_id, context, max_output) in [
        ("prime-intellect/intellect-4:free", 1_048_576.0, 131_072.0),
        ("nvidia/nemotron-3.5-super-vl:free", 1_000_000.0, 131_072.0),
        ("scaledown/toolcall:free", 1_000_000.0, 900_000.0),
        ("scaledown/toolcall-fast:free", 100_000.0, 90_000.0),
        ("upstage/solar-mini-4-5-free", 524_288.0, 131_072.0),
        ("recursive/flint-v1.1:free", 262_144.0, 235_929.0),
        ("liquid/lfm-3-1.7b:free", 262_144.0, 8_192.0),
        (
            "nvidia/nemotron-3-ultra-550b-a55b:free",
            1_000_000.0,
            65_536.0,
        ),
        ("nvidia/nemotron-3.5-lightning:free", 1_000_000.0, 65_536.0),
        (
            "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free",
            256_000.0,
            65_536.0,
        ),
    ] {
        let free = kilo
            .catalog
            .iter()
            .find(|m| m.id == free_id)
            .unwrap_or_else(|| panic!("missing free row {free_id}"));
        assert_eq!(free.pricing.input, 0.0, "{free_id}");
        assert_eq!(free.pricing.output, 0.0, "{free_id}");
        assert_eq!(free.pricing.cache_read, Some(0.0), "{free_id}");
        assert_eq!(free.pricing.cache_write_5m, Some(0.0), "{free_id}");
        assert_eq!(free.pricing.cache_write_1h, Some(0.0), "{free_id}");
        assert_eq!(free.context_window, Some(context), "{free_id}");
        assert_eq!(free.max_output_tokens, Some(max_output), "{free_id}");
    }
    let auto_free = kilo
        .catalog
        .iter()
        .find(|m| m.id == "kilo-auto/free")
        .expect("auto free");
    assert_eq!(auto_free.context_window, Some(256_000.0));
    assert_eq!(auto_free.max_output_tokens, Some(32_768.0));
    // The auto rows route by tier; only `small` names a rate.
    let small = kilo
        .catalog
        .iter()
        .find(|m| m.id == "kilo-auto/small")
        .expect("auto small");
    assert_eq!(small.pricing.input, 0.05);
    assert_eq!(small.pricing.output, 0.4);
    assert_eq!(small.pricing.cache_read, Some(0.005));
    // Kilo proxies the whole catalog: tools, images and reasoning are all
    // claimed, and no id prefix belongs to kilo itself.
    assert!(kilo.capabilities.tools);
    assert!(kilo.capabilities.images);
    assert!(kilo.capabilities.reasoning);
    assert!(kilo.model_prefixes.is_empty());
}

#[test]
fn kilo_catalog_matches_the_generated_descriptor_and_default() {
    let generated: serde_json::Value = serde_json::from_str(include_str!(
        "../../omni-control/data/provider-catalog.json"
    ))
    .expect("generated catalog");
    let registry = omni_router::Providers::builtin();
    let actual = registry.get("kilo").expect("registered");
    let expected = generated["kilo"]["catalog"]["models"]
        .as_array()
        .expect("models");
    assert!(!expected.is_empty());
    assert_eq!(actual.catalog.len(), expected.len());
    for (actual, expected) in actual.catalog.iter().zip(expected) {
        assert_eq!(actual.id, expected["id"]);
        assert_eq!(actual.label, expected["label"]);
        assert_eq!(
            actual.pricing,
            serde_json::from_value(expected["pricing"].clone()).expect("pricing")
        );
        assert_eq!(
            actual.context_window,
            expected["limits"]["contextWindow"].as_f64()
        );
        assert_eq!(
            actual.max_output_tokens,
            expected["limits"]["maxOutputTokens"].as_f64()
        );
    }
    // The default model is a row the router can actually price.
    let default = generated["kilo"]["catalog"]["defaultModel"]
        .as_str()
        .expect("defaultModel");
    assert_eq!(default, "anthropic/claude-sonnet-5");
    assert!(actual.catalog.iter().any(|m| m.id == default));
}
