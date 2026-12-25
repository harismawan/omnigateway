#[test]
fn builtin_anthropic_uses_generated_prices_and_limits() {
    let providers = omni_router::Providers::builtin();
    let catalog = &providers.get("anthropic").expect("provider").catalog;
    assert_eq!(catalog.len(), 11);
    let fable = &catalog[0];
    assert_eq!(fable.id, "claude-fable-5-2");
    assert_eq!(fable.pricing.input, 8.0);
    assert_eq!(fable.pricing.output, 40.0);
    assert_eq!(fable.pricing.cache_read, Some(0.2));
    assert_eq!(fable.pricing.cache_write_5m, Some(10.0));
    assert_eq!(fable.pricing.cache_write_1h, Some(16.0));
    assert_eq!(fable.context_window, Some(1_000_000.0));
    assert_eq!(fable.max_output_tokens, Some(128_000.0));
    // (id, label, input, output, cacheRead, cacheWrite5m, cacheWrite1h)
    for (id, label, input, output, cache_read, write_5m, write_1h) in [
        (
            "claude-opus-5-6",
            "Claude Opus 5.6",
            4.0,
            20.0,
            0.2,
            5.0,
            8.0,
        ),
        (
            "claude-sonnet-5-6",
            "Claude Sonnet 5.6",
            2.0,
            10.0,
            0.1,
            2.5,
            4.0,
        ),
    ] {
        let model = catalog
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing row {id}"));
        assert_eq!(model.label, label);
        assert_eq!(model.pricing.input, input, "{id}");
        assert_eq!(model.pricing.output, output, "{id}");
        assert_eq!(model.pricing.cache_read, Some(cache_read), "{id}");
        assert_eq!(model.pricing.cache_write_5m, Some(write_5m), "{id}");
        assert_eq!(model.pricing.cache_write_1h, Some(write_1h), "{id}");
        assert_eq!(model.context_window, Some(1_000_000.0), "{id}");
        assert_eq!(model.max_output_tokens, Some(128_000.0), "{id}");
    }
    let opus = catalog
        .iter()
        .find(|m| m.id == "claude-opus-5-5")
        .expect("opus");
    assert_eq!(opus.pricing.input, 4.0);
    assert_eq!(opus.pricing.cache_write_1h, Some(8.0));
    assert_eq!(opus.context_window, Some(1_000_000.0));
    assert_eq!(opus.max_output_tokens, Some(128_000.0));
    assert!(providers.get("custom").expect("custom").catalog.is_empty());
}

#[test]
fn the_anthropic_default_is_a_priced_catalog_row() {
    let generated: serde_json::Value = serde_json::from_str(include_str!(
        "../../omni-control/data/provider-catalog.json"
    ))
    .expect("generated catalog");
    let default = generated["anthropic"]["catalog"]["defaultModel"]
        .as_str()
        .expect("defaultModel");
    assert_eq!(default, "claude-opus-5-6");
    let providers = omni_router::Providers::builtin();
    let catalog = &providers.get("anthropic").expect("provider").catalog;
    assert!(catalog.iter().any(|m| m.id == default));
}
