# Monitor scheduled tasks in your Rust app

Record task starts, completions, failures, skips and runtimes in your application's database. Check completion deadlines and optionally send monitoring pings to Oh Dear.

```rust
# fn main() -> Result<(), spatie_schedule_monitor::RegistrationError> {
use laravel::schedule::Schedule;
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

let monitor = ScheduleMonitor::new([
    MonitoredTask::new("search-crawl", "0 2 * * 1")?
        .timezone("Europe/Brussels")?
        .grace_minutes(45),
])?;

let mut schedule = Schedule::default();
monitor.register("search-crawl", schedule.command("site-search:crawl --sync"))?
    .without_overlapping();
# assert_eq!(monitor.cron_checks()[0].grace_time_in_minutes, 45);
# Ok(())
# }
```

## Support us

[<img src="https://spatie.be/github-ad-image/laravel-schedule-monitor-rust.jpg" width="419px" />](https://spatie.be/github-ad-click/laravel-schedule-monitor-rust)

We invest a lot of resources into creating [best in class open source packages](https://spatie.be/open-source). You can support us by [buying one of our paid products](https://spatie.be/open-source/support-us).

We highly appreciate you sending us a postcard from your hometown, mentioning which of our package(s) you are using. You'll find our address on [our contact page](https://spatie.be/about-us). We publish all received postcards on [our virtual postcard wall](https://spatie.be/open-source/postcards).

## Documentation

All documentation is available [on our documentation site](https://spatie.be/docs/laravel-schedule-monitor-rust/v1/introduction).

You can install the package with Cargo:

```sh
cargo add spatie-laravel-schedule-monitor
```

## Testing

```sh
cargo test --locked --all-targets --all-features
cargo test --locked --doc --all-features
```

Build integration-test applications with Laravel's `for_testing` defaults. Use `with_envs` for additional environment values rather than replacing the generated key and defaults. See the [testing guide](docs/testing.md).

## Changelog

Please see [CHANGELOG](CHANGELOG.md) for more information on what has changed recently.

## Contributing

Please see [CONTRIBUTING](CONTRIBUTING.md) for details.

## Security vulnerabilities

Please review [our security policy](SECURITY.md) on how to report security vulnerabilities.

## Credits

- [Freek Van der Herten](https://github.com/freekmurze)
- [All Contributors](https://github.com/spatie/laravel-schedule-monitor-rust/graphs/contributors)

## License

The MIT License (MIT). Please see [License File](LICENSE.md) for more information.
