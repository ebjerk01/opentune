//! Command handlers, one module per area, and the dispatcher that routes a
//! parsed [`Command`] to them.
use crate::cli::{Command, ContainerAction};
use crate::context::CliContext;
use crate::{
    bsl_cmd, candump, ctrldef_cmd, doip_cmd, dsg_cmd, gps_cmd, haldex_cmd, obd_cmd, recipe_cmd,
    romraider_cmd, seedkey_cmd, ts_cmd,
};
use anyhow::Result;

pub mod actuator;
pub mod checksum;
pub mod container;
pub mod contrib;
pub mod defs;
pub mod device;
pub mod engines;
pub mod formats;
pub mod image;
pub mod kwp_adapt;
pub mod module_flash;
pub mod reference;

/// Run one parsed core subcommand.
pub fn dispatch(ctx: &CliContext, cmd: Command) -> Result<()> {
    let reg = ctx.registry();
    match cmd {
        Command::Drivers => device::drivers(ctx),
        Command::Info(conn) => device::info(ctx, conn),
        Command::Read {
            conn,
            addr,
            len,
            out,
            plan,
            transport,
        } => device::read(ctx, conn, addr, len, out, plan, transport),
        Command::Diff { a, b } => image::diff_files(a, b),
        Command::Checksum { action } => checksum::run(ctx, action),
        Command::Flash {
            conn,
            addr,
            data,
            min_mv,
            vault,
            resume,
            transcript,
            chunk_size,
            module,
        } => {
            if module.uds_module {
                return module_flash::run(
                    ctx,
                    module_flash::FlashCommon {
                        conn,
                        addr,
                        data,
                        min_mv,
                        vault,
                        resume,
                        transcript,
                    },
                    *module,
                );
            }
            let (Some(addr), Some(data)) = (addr, data) else {
                anyhow::bail!("flash needs --addr and --data (or --uds-module --container)");
            };
            device::flash(
                ctx, conn, addr, data, min_mv, vault, resume, transcript, chunk_size,
            )
        }
        Command::Dump {
            conn,
            addr,
            len,
            vault,
            plan,
        } => device::dump(ctx, conn, addr, len, vault, plan),
        Command::Findmaps {
            stock,
            tuned,
            single,
            gap,
            min_len,
            emit,
        } => image::findmaps(stock, tuned, single, gap, min_len, emit),
        Command::Ecudefs { action } => defs::ecudefs(action),
        Command::Identify {
            conn,
            transport,
            ecudefs,
            catalog,
        } => device::identify(ctx, conn, transport, ecudefs, catalog),
        Command::Db { action } => defs::db(action),
        Command::Dtc { code } => reference::dtc(code),
        Command::Vin { vin } => reference::vin(vin),
        Command::DecodePart { part } => reference::decode_part(part),
        Command::Compare {
            ecudefs,
            def,
            stock,
            tuned,
            map,
        } => image::compare(ecudefs, def, stock, tuned, map),
        Command::ImportXdf {
            file,
            into,
            out,
            strict,
        } => formats::import_xdf(file, into, out, strict),
        Command::ImportFastecu {
            file,
            rom,
            base_dir,
            into,
            out,
            strict,
        } => formats::import_fastecu(file, rom, base_dir, into, out, strict),
        Command::ImportEcuflash { file, into } => formats::import_ecuflash(file, into),
        Command::ImportRomraiderLogger(args) => romraider_cmd::import(args),
        Command::ExportRomraiderLogger(args) => romraider_cmd::export(args),
        Command::ImportOls {
            file,
            version,
            into,
        } => formats::import_ols(file, version, into),
        Command::Packs { dir, action } => match action {
            Some(a) => contrib::packs_action(a),
            None => defs::packs(dir),
        },
        Command::PrivacyScan {
            paths,
            allow,
            github,
        } => contrib::privacy_scan(paths, allow, github),
        Command::ImportA2l { file, into, base } => formats::import_a2l(file, into, base),
        Command::Vault { dir, verify } => device::vault(dir, verify),
        Command::A2l2Xdf {
            file,
            out,
            base,
            only,
        } => formats::a2l2xdf(file, out, base, only),
        Command::ExportXdf { ecudefs, def, out } => formats::export_xdf(ecudefs, def, out),
        Command::ExportA2l { ecudefs, def, out } => formats::export_a2l(ecudefs, def, out),
        Command::Scan {
            dir,
            human,
            catalog,
            ecudefs,
        } => reference::scan(dir, human, catalog, ecudefs),
        Command::Container { action } => match action {
            ContainerAction::Unpack {
                input,
                pair,
                flat,
                fill,
                outdir,
                frf_key,
                aes_key,
                aes_iv,
                xor_key,
                sgo_table,
                sgo_cipher,
            } => container::container_unpack(container::ContainerUnpackArgs {
                input,
                pair,
                flat,
                fill,
                outdir,
                frf_key,
                aes_key,
                aes_iv,
                xor_key,
                sgo_table,
                sgo_cipher,
            }),
            ContainerAction::Identify { input, pair } => {
                container::container_identify(&input, pair.as_deref())
            }
        },
        Command::Cbf { file, json, dtcs } => reference::cbf(file, json, dtcs),
        Command::Coding { action } => engines::run_coding(reg, action),
        Command::Adaptation {
            def,
            driver,
            store,
            timeout_ms,
            action,
        } => engines::run_adaptation(ctx, &def, &driver, store.as_deref(), timeout_ms, action),
        Command::Autoscan {
            modules,
            driver,
            link,
            store,
            timeout_ms,
            json,
            verbose,
        } => engines::run_autoscan(
            reg,
            &modules,
            &driver,
            &link,
            store.as_deref(),
            timeout_ms,
            json,
            verbose,
        ),
        Command::Uds { action } => device::uds(ctx, action),
        Command::Service {
            script,
            driver,
            store,
            timeout_ms,
            seedkey,
            action,
        } => engines::run_service(
            ctx,
            &script,
            &driver,
            store.as_deref(),
            timeout_ms,
            seedkey.as_deref(),
            action,
        ),
        Command::Simulate {
            dids,
            require_security_write,
            requests,
        } => engines::run_simulate(&dids, require_security_write, &requests),
        Command::Obd { action } => obd_cmd::run(reg, action),
        Command::Log {
            def,
            driver,
            store,
            timeout_ms,
            run,
            out,
            fast,
            dynamic_did,
            max_record,
            fast_session,
            gps,
            gps_baud,
            gps_speed_param,
            ssm,
            trigger,
            params,
        } => {
            let fast =
                engines::fast_log_config(fast, &dynamic_did, max_record, fast_session.as_deref())?;
            let gps = gps.map(|source| engines::LogGps {
                source,
                baud: gps_baud,
                speed_param: gps_speed_param,
            });
            engines::run_log(
                reg,
                &def,
                &driver,
                store.as_deref(),
                timeout_ms,
                &run,
                out.as_deref(),
                &params,
                fast,
                gps,
                &ssm,
                &trigger,
            )
        }
        Command::Candump(args) => candump::run(reg, args),
        Command::Recording { action } => crate::recording_cmd::run(action),
        Command::Recipe { action } => recipe_cmd::run(ctx, action),
        Command::Haldex { action } => haldex_cmd::run(reg, action),
        Command::Dsg { action } => dsg_cmd::run(reg, action),
        Command::Controller { action } => ctrldef_cmd::run(reg, action),
        Command::Ts { action } => ts_cmd::run(action),
        Command::Doip { action } => doip_cmd::run(action),
        Command::Seedkey { action } => seedkey_cmd::run(action),
        Command::Bsl { action } => bsl_cmd::run(action),
        Command::Gps(args) => gps_cmd::run(args),
    }
}
