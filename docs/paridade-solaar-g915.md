# Paridade com o Solaar 1.1.20 no G915 X LS TKL

Hardware: Logitech G915 X LS TKL no receptor Lightspeed `046d:c547` (WPID `40B6`).
O `solaar show` deste aparelho lista 35 features HID++ 2.0. Há `0x8071` v4 e
`0x8081` v0. Não há `0x8070`, `0x1982`, `0x1b04`, `0x8060`, `0x8061`, `0x40a2`,
`0x40a3`, `0x8010`, `0x8020` nem `0x8030`.

O Solaar 1.1.20 é GPL-2.0. Serve só como referência de comportamento observável
(o que o `solaar show` imprime e o que a luz faz). Nenhum código dele é copiado
nem traduzido. Os layouts de função abaixo vêm do crate `openlogi-hidpp` (0BSD)
e da especificação HID++ 2.0 que esse crate já modela. Onde o dump e a
especificação não fecham o formato de um parâmetro, o plano pede uma leitura,
não um chute.

O que já está no agente é o interruptor `lighting.enabled = false`, os efeitos
voláteis `0x8071` da seção 1 (sem a UI) e as linhas da tabela marcadas «Tem».
O resto deste ficheiro é plano.

## 1. Efeitos de luz (`0x8071` v4, volátil)

`crates/openlogi-device/src/write/lighting/rgb.rs` pinta a cor fixa
(`effectID` 0x01, Static) em cada cluster que a oferece, em RAM
(`RgbPersistence::VOLATILE`), e um quadro `0x8081` da mesma cor por baixo do
mesmo controle de software. Com `effect` diferente de `static`, ou com um
logo que pede outra coisa, o mesmo writer lê `getEffectInfo` e escreve o
efeito no índice que o cluster listou. `lighting.enabled = false` e
`effect = "onboard"` não pintam preto: devolvem o controle `0x8071` e o
teclado volta ao efeito onboard. Ver `host_lighting`, `DeviceOp::lighting` e
`apply_lighting_off`. A UI fica de fora desta entrega.

### O que o aparelho anuncia

Zonas (clusters) vistas no dump:

| Zona | Índice | Efeitos (id, nome no dump) | Parâmetros que o dump mostra |
|---|---|---|---|
| Primary | 0 | `0x00` Disabled, `0x01` Static, `0x0a` Breathe, `0x15` Cycle, `0x16` Wave, `0x17` Ripple | Static: color, ramp. Breathe: color, period, form, intensity. Cycle: saturation, period, intensity. Wave: saturation, period, intensity, direction. Ripple: color, saturation, period |
| Logo | 1 | `0x00` Disabled, `0x01` Static, `0x0a` Breathe, `0x15` Cycle | os mesmos, sem Wave nem Ripple |

Estado observado, sem números de série: LED Control gravado `True`, ao vivo
`False` (o firmware é quem manda). Primary gravado e ao vivo: efeito 22
(`0x16` Wave), cor `62a0ea`, direção 1, intensidade 100, período 5000 ms,
saturação 255. Logo gravado e ao vivo: efeito 1 (Static), cor `1a5fb4`.
Idle gravado: efeito 22, cor `000000`, direção 1, intensidade 51, período
5000 ms, saturação 255. Idle ao vivo: efeito 128, intensidade 50 — formato
diferente do gravado; não tratar 128 como efeito de cluster até uma leitura
de `getRgbPowerMode`. Idle timeout 1 minuto nos dois. Sleep timeout gravado
10 minutos, ao vivo 5. Brilho `0x8040` gravado 50, ao vivo 25. `0x8081`:
todos os ids impressos a `-1` (sem cor por tecla).

Os offsets dos 10 bytes de `setRgbClusterEffect` **não** se copiam do Solaar
nem do PR `#2023`. Esse PR é `0x8070`: ciclo `0x03`, respiração `0x0a`,
layout próprio. Aqui o ciclo é `0x15` e a respiração é `0x0a` **dentro do
`0x8071`**, com lista por cluster. A implementação lê `getEffectInfo`
(`RgbEffectsFeature::get_effect_info`) e só escreve um efeito cujo `effect_id`
o cluster listou. Cluster sem esse id fica como está (a lição do G213 no
`#2023`: não espalhar um efeito fixo por zonas que não o têm).

### Funções `0x8071` que o plano usa

Já existem em `crates/openlogi-hidpp/src/feature/rgb_effects.rs`.

| Função | Uso | Persistência |
|---|---|---|
| `getInfo` / `get_device_info`, `get_cluster_info`, `get_effect_info` | Descobrir clusters, `location`, `effect_id`, capabilities e período por defeito. Só leitura. | nenhuma |
| `setRgbClusterEffect` | Disabled, Static, Breathe, Cycle, Wave, Ripple, no índice que o cluster reportou | `VOLATILE` + `PowerModeTarget::FullPower`. EEPROM só com um «gravar no teclado» explícito |
| `manageSwControl` | Enquanto um efeito do host está activo, `ALL_CLUSTERS`. Em `enabled = false`, saída do agente, ou efeito `onboard`: `release_rgb_control` | volátil. Não escrever o bit «LED Control (saved)» |
| `getRgbPowerModeConfig` / `setRgbPowerModeConfig` | Idle timeout = `no_activity_timeout_to_power_save`, sleep timeout = `no_activity_timeout_to_off` (segundos) | a escrita é a config ao vivo. Não chamar `set_nv_config` no mesmo passo |
| `getRgbPowerMode` | Leitura. Não usar `PowerOff` como «apagar as teclas» | nenhuma |

Fora deste plano: `set_led_bin_info` (calibração de fábrica), `shutdown`,
`set_multi_led_cluster_pattern` até a leitura dizer que o cluster o tem,
e qualquer `NON_VOLATILE` por padrão.

`0x8081` (`PerKeyLightingFeature` em `per_key_lighting.rs`): presença de zonas
e quadro volátil por id. Com motor `0x8071`, o quadro continua por baixo do
mesmo lease (o firmware pinta o efeito dele por cima se o host largar o
cluster). `-1` no dump significa «sem override»; o editor futuro não escreve
essas teclas.

### Configuração (`config.toml`)

Campos novos, todos opcionais. Config antiga continua `static` com a cor
actual. `deny_unknown_fields` rejeita isto em builds velhos — o mesmo custo
de qualquer campo novo.

```toml
[devices.<chave>.lighting]
enabled = true
color = "62A0EA"
brightness = 100
# onboard | static | breathe | cycle | wave | ripple
# enabled = false ignora o efeito e devolve o teclado ao firmware
effect = "wave"
effect_period_ms = 5000
effect_intensity = 100
effect_saturation = 255
effect_direction = 1

[devices.<chave>.lighting.zones.logo]
effect = "static"
color = "1A5FB4"

[devices.<chave>.lighting.power]
idle_timeout_s = 60
sleep_timeout_s = 300
# false: não chama set_nv_config nem RgbPersistence::NON_VOLATILE
persist = false
```

`brightness` hoje escala a cor no host (`lighting_rgb`). O brilho de hardware
`0x8040` fica noutra chave (`lighting.hardware_brightness`) para não misturar
os dois. Primary sem seção de zona usa o bloco de cima. Logo sem seção
acompanha o Primary se o efeito existir na lista dele; senão fica quieto.

### UI e CLI

UI: no cartão Lighting, um selector com os efeitos que **esse** cluster
listou, mais sliders dos parâmetros que `getEffectInfo` marcar. Logo só
aparece se o cluster 1 existir. «Light the keys» desligado continua a ser
`enabled = false` (onboard), não preto.

CLI: não entra no `openlogi api lighting` do `#2582`. Esse comando só lê e
grava `enabled` / cor / brilho. `openlogi diag lighting --effect` escreve o
efeito `0x8071` (ou `onboard`, que larga o controle). Sem `--effect`, segue
a cor fixa.

### Como convive com os PRs do upstream

| PR | O que é | Relação |
|---|---|---|
| [#2023](https://github.com/AprilNEA/OpenLogi/pull/2023) | Respiração e ciclo em `0x8070`, volátil, por zona | Outro motor. O G915 X não tem `0x8070`. Não reutilizar ids nem offsets. Se os dois existirem no mesmo binário, o agente escolhe `0x8070` só quando o aparelho o tem (a ordem Auto de hoje) e `0x8071` quando não. |
| [#2751](https://github.com/AprilNEA/OpenLogi/pull/2751) | Com `0x8071` seguro, acordar e repintar depois do idle | Só faz sentido enquanto o host **segura** o cluster. `enabled = false` não tem lease: o listener não arranca e não repinta. Um efeito do host precisa do repaint do `#2751`, mas a repintar o efeito configurado, não só Static. Não tomar `POWER_MODES` se o usuário está a editar o timeout do firmware. |
| [#2582](https://github.com/AprilNEA/OpenLogi/pull/2582) (issue [#2581](https://github.com/AprilNEA/OpenLogi/issues/2581)) | `openlogi api lighting` grava o interruptor, a cor e o brilho | `--set off` passa a largar o onboard (este PR), não a pintar preto. Não acrescentar `effect` a esse protocolo. |

## 2. Tabela de paridade

«Esforço» é o tamanho da mudança (módulos, schema, risco de flash), não um
prazo. «Não tem» inclui feature que o registo HID++ só nomeia, sem wrapper
usado pelo agente.

| O que o Solaar mostra | Feature | OpenLogi agora | Esforço | Risco |
|---|---|---|---|---|
| Interruptor da luz do host / LED Control ao vivo | `0x8071` `manageSwControl` | Tem, neste PR. `lighting_request` em `crates/openlogi-agent-core/src/hardware.rs`; release em `release_rgb_control` / `apply_lighting_off` | feito | baixo: volátil. Não gravar o bit saved |
| Cor fixa (Static) em todas as zonas que a têm | `0x8071` `setRgbClusterEffect` id `0x01` | Tem. `RgbEngine::apply` em `write/lighting/rgb.rs`, chamado por `LightingWrite::apply_on` | feito | baixo: RAM. Reaplica na reconexão (`reapply_volatile_settings`) |
| Brilho no host (escala a cor) | nenhum HID++; é o campo `brightness` | Tem. `lighting_rgb` | feito | nenhum |
| Breathe, Cycle, Wave, Ripple, Disabled por zona | `0x8071` ids `0x0a`, `0x15`, `0x16`, `0x17`, `0x00` | Tem, volátil. `RgbEngine::apply_animation` escreve o índice que `getEffectInfo` listou. Sem UI | feito | baixo: RAM. Não usar `NON_VOLATILE` |
| Efeito gravado no teclado (o que volta com LED Control falso) | `0x8071` persistência NV / `get_onboard_effect_info` | Mostra, com `effect = "onboard"` ou `enabled = false`. Não edita o gravado | médio para ler, grande para gravar | alto: EEPROM |
| Idle effect | `0x8071` efeito em `PowerModeTarget::PowerSave`, mais `getRgbPowerMode` | Não tem. Tipos existem (`RgbPowerMode`, `PowerModeTarget`); o agente não os chama | médio | médio. O idle ao vivo do dump não tem a forma do gravado |
| Idle timeout / Sleep timeout | `0x8071` `get/set_power_mode_config` | Não tem. `RgbPowerModeConfig` já tem os dois `u16` em segundos | pequeno para a config ao vivo | médio se for par a `set_nv_config` (flash). Gravado e ao vivo já divergem (10 min vs 5 min) |
| Luz por tecla | `0x8081` | Parcial: cor única em todas as zonas. `PerKeyV2Target::paint` em `write/lighting.rs` | grande (mapa de teclas + UI) | médio: exige o lease `0x8071`, senão o firmware tapa o quadro. Não gravar o quadro |
| Brilho de hardware (dump: 25 ao vivo, 50 gravado) | `0x8040` | Não tem no agente. `BrightnessControlFeature::get/set_brightness` existe e não é chamado. O slider da UI escala a cor | pequeno | médio: `set_brightness` pode ser o valor gravado; ler `get_info` antes. Não usar isto como `lighting.brightness` |
| Bateria 36%, a descarregar | `0x1004` v5 | Tem leitura. `read_battery` em `crates/openlogi-device/src/inventory/features.rs` | feito | baixo: só leitura |
| Report rate 8 ms | não está na tabela de 35 features (`0x8060`/`0x8061` ausentes) | O agente sabe report rate para quem tem `0x8060`/`0x8061` (`set_report_rate_on`). Neste teclado a capability fica falsa | nenhum até uma leitura mostrar a feature | não escrever `0x8061` num aparelho que não a tem |
| Perfis onboard | `0x8101` v0 | Não tem. O agente modela `0x8100` (`get_onboard` em `write/onboard.rs`), que este teclado não anuncia | grande | alto: escrever perfil é flash e pode substituir o mapa de teclas do firmware |
| Teclas G / M / macros | `0x8010` / `0x8020` / `0x8030` | O agente tem isto para outros teclados (`session/keyboard.rs`, `Capabilities::g_keys`). **Este** dump não lista as três features | nenhum neste aparelho | não activar o row de G-keys sem a feature |
| Remap / lista de controlos | `0x1b05` v1 e `0x1b10` v0 | Não tem wrapper. O registo conhece `0x1b04`, que este teclado não tem. Há um teste de chamada crua a `0x1b05` em `write/tests.rs` | grande | alto: `0x1b05` grava o mapa. `0x1b10` primeiro só se lê |
| Desactivar teclas | `0x4523` v1 | Não tem. O agente implementa `0x4521` (`DisableKeysFeature`) e `0x4522`. Nenhum dos dois está no dump | médio, feature nova | médio: é uma máscara de teclas, confirmar por leitura antes de escrever |
| Layout | `0x4540` v1 | Nome no registo (`KeyboardInternationalLayouts`), sem wrapper e sem UI. O layout de host do OpenLogi é `0x4531`, ausente aqui | médio, depois de ler | médio: pode gravar o layout de fábrica |
| Fn / modificadores Logi | `0x8051` v0. Não há `0x40a0`/`0x40a2`/`0x40a3` | Fn-lock do OpenLogi (`set_fn_lock_on`, `Capabilities::fn_lock`) não se aplica a este teclado. `0x8051` não está no registo | médio, depois de ler | médio até se saber se a escrita é volátil |
| Nome amigável | `0x0007` | Wrapper `DeviceFriendlyNameFeature`. O agente não o edita neste fluxo | pequeno se for só mostrar | baixo se for só leitura |
| Estado wireless / reconexão | `0x1d4b` | Tem. O inventário trata a notificação e `reapply_reconnected_on_next_refresh` reaplica o volátil. Com a luz desligada, a reaplicação não manda preto | feito para o evento | baixo |
| Reset | `0x1802` | Só o nome no registo | não fazer | alto: repõe o aparelho |
| DFU `0x00d0`, OOB `0x1805`, hidden `0x1e00` e as features `unknown:*` | várias | Não são configuração de usuário | não fazer | alto |
| Regras do Solaar («rules cannot access modifier keys in Wayland») | nenhuma feature; é o motor de regras do Solaar | Não tem, e não faz parte do HID++ deste teclado | fora de escopo | — |

## 3. Ordem de PRs

Cada um cabe numa revisão. Nenhum grava EEPROM salvo o que diz «gravar».

1. **Feito neste PR.** `lighting.enabled = false` larga o `0x8071` e não pinta preto, na hora e na reconexão. Leases de outros routes ficam.
2. **Leitura.** `openlogi diag` imprime clusters, `effect_id`, capabilities, sw control, power-mode config e brilho `0x8040`, sem `set*`. Confirma os parâmetros do Wave/Ripple no aparelho real.
3. **Feito.** Efeitos voláteis `0x8071`: schema da seção 1, CLI, escrita RAM, reaplicar na reconexão. Sem UI. `enabled = false` continua a largar o lease. Sem `0x8070`.
4. **Repintar depois do idle** no espírito do `#2751`, só com lease activo, a reenviar o efeito do passo 3. Não segurar `POWER_MODES` para isso se der para acordar só com o efeito.
5. **Brilho `0x8040`** separado do scale do host. Ler o intervalo. Não gravar até haver um botão «guardar».
6. **Timeouts de idle e sleep** via `set_power_mode_config`, volátil. `persist = true` fica para um PR próprio.
7. **Quadro `0x8081` por tecla**, por baixo do lease, volátil. O efeito de zona e o quadro não se pisam: o efeito `static` é a base, como `apply_per_key` já faz para a cor única.
8. **`0x8101` só leitura** (perfil activo, lista). Escrita noutro PR, com o risco de flash no título.
9. **`0x1b10` leitura, depois `0x1b05`** se a leitura mostrar controlos que o usuário muda. Sem `0x1b04`.
10. **`0x4523`** depois de uma leitura da máscara. Não reutilizar a máscara do `0x4521`.
11. **`0x8051` e `0x4540`** só se a leitura mostrar um interruptor (Fn, layout). Até lá o painel de Fn-lock fica escondido, porque a capability actual é falsa.

Não há PR para DFU, reset, hidden features, LED bin, nem para teclas G/M neste aparelho.

## 4. Leituras que ainda faltam

Correr com o agente OpenLogi **parado**. Não atribuir valores no Solaar
(`solaar config chave = valor` escreve).

```sh
solaar config
```

E, no binário deste PR, só funções de leitura (o primeiro byte `00` é o Get
do `manage*` / `getInfo` no nosso `RgbEffectsFeature`; não usar função 1, 2,
3, 4, 6 ou 9 do `0x8071`):

```sh
openlogi diag features
openlogi diag battery --device "G915"
openlogi diag hidpp --device "G915" --feature 0x8071 --call "0 ff ff 00"
openlogi diag hidpp --device "G915" --feature 0x8071 --call "0 00 ff 00"
openlogi diag hidpp --device "G915" --feature 0x8071 --call "0 01 ff 00"
# efeito N do cluster: o terceiro byte deixa de ser ff. Ex.: efeito 0 do Primary.
openlogi diag hidpp --device "G915" --feature 0x8071 --call "0 00 00 00"
openlogi diag hidpp --device "G915" --feature 0x8071 --call "5 00"
openlogi diag hidpp --device "G915" --feature 0x8071 --call "7 00"
openlogi diag hidpp --device "G915" --feature 0x8071 --call "8 00"
openlogi diag hidpp --device "G915" --feature 0x8040 --call "0"
openlogi diag hidpp --device "G915" --feature 0x8040 --call "1"
openlogi diag hidpp --device "G915" --feature 0x8081 --call "0 00"
openlogi diag hidpp --device "G915" --feature 0x4523 --call "0"
openlogi diag hidpp --device "G915" --feature 0x8101 --call "0"
openlogi diag hidpp --device "G915" --feature 0x1b10 --call "0"
openlogi diag hidpp --device "G915" --feature 0x8051 --call "0"
openlogi diag hidpp --device "G915" --feature 0x4540 --call "0"
```

`openlogi diag hidpp` avisa que uma chamada pode escrever. As de cima são os
Gets já tipados no crate, ou a função 0. Parar se uma resposta vier com erro
HID++ em vez de repetir com outros bytes. Não incluir números de série no
que for colado de volta.
