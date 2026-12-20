#[test]
fn builtin_anthropic_uses_generated_prices_and_limits() {
    let providers = omni_router::Providers::builtin();
    let catalog = &providers.get("anthropic").expect("provider").catalog;
    assert_eq!(catalog.len(), 9);
    let fable = &catalog[0];
    assert_eq!(fable.id, "claude-fable-5-2");
    assert_eq!(fable.pricing.input, 8.0);
    assert_eq!(fable.pricing.output, 40.0);
    assert_eq!(fable.pricing.cache_read, Some(0.2));
    assert_eq!(fable.pricing.cache_write_5m, Some(10.0));
    assert_eq!(fable.pricing.cache_write_1h, Some(16.0));
    assert_eq!(fable.context_window, Some(1_000_000.0));
    assert_eq!(fable.max_output_tokens, Some(128_000.0));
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
