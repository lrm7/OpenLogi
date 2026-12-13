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
voláteis `0x8071` da seção 1 (sem a UI), o idle e o sleep feitos pelo host, o
brilho `0x8040`, os timeouts ao vivo e as linhas da tabela marcadas «Tem».
O resto deste ficheiro é plano.

## Premissa corrigida

O teste do `5cca2df` no G915 X deixou o ping e a varredura quietos, e o
teclado mesmo assim não escureceu. O claim era controle `01` e eventos `06`,
sem `POWER_MODES`. Depois dele, nenhum quadro `0x8071` não solicitado chegou.

Com o host no controle, quem faz idle e sleep é o host. O firmware só avisa
que ficou parado (função 1, `sw=0`, primeiro byte `0`, o resto a zero) e,
quando os eventos pedem, que houve actividade (primeiro byte `1`). Quem
escurece, numa rampa volátil até 50% do brilho configurado, e quem apaga, com
a função 8 `01 03 00` depois de `max(sleep − idle, 0)` segundos lidos da
função 7, é o host. Ao chegar o tipo 1, o host manda a função 8 `01 01 00`,
repinta o efeito do utilizador e volta os eventos a `04`. Não há plano B se
a tecla, com eventos `02`, não produzir o tipo 1.

O claim do agente é a função 5 com controle `anterior | ALL_CLUSTERS |
POWER_MODES` e eventos `04`. No idle troca só o byte de eventos para `02`.
Ao sair, se a luz estiver apagada manda `01 01 00` e depois repõe o claim
anterior, também se o processo largar o guarda. Não escreve a função 7, não
chama `set_nv_config`, não grava EEPROM e não manda `0x8101`.

`openlogi diag rgb-events` só observa. Lê `get_sw_control` e
`get_power_mode_config`, grava o claim pedido, pinta uma vez um Static
volátil em cada cluster que o lista (`RgbPersistence::VOLATILE`,
`FullPower`) e, durante N segundos, imprime cada quadro `0x8071` não
solicitado: função, software id, primeiro byte e payload. No fim, no Ctrl-C,
e ao largar o comando, repõe o claim lido e imprime `get_power_mode`. Não
escreve a função 7, não chama `set_nv_config` e não grava EEPROM.

A matriz foi corrida neste G915 X, com o snapshot `00/00`, idle 60 s, sleep
300 s e flags `0x0000`. Cada aviso chegou em rajada, com recuo de cerca de
30/60/125/250/500/1000/2000 ms: 8 quadros para o tipo `00`, 5 para o tipo
`01`. O idle conta desde a última tecla antes do claim. Todos os quadros
foram `fn=1 sw=0`, primeiro byte o tipo e o resto zero.

| | controle | eventos | o que o teclado fez |
|---|---|---|---|
| A | `01` | `06` | nenhum quadro. Power mode full no fim |
| B | `03` | `06` | 5 quadros tipo `01` logo após o claim e 8 do tipo `00` cerca de 38 s depois. Uma tecla depois do `00` não produziu tipo `01`. Power full |
| C | `03` | `04` | 8 quadros tipo `00` cerca de 35 s depois. Nenhum tipo `01`, nem no claim nem na tecla. Power full |
| D | `01` | `04` | nenhum quadro. O firmware apagou sozinho, sem escurecer, acendeu com Shift e terminou em power-save `0x02` |

`POWER_MODES` (o bit de controle `0x02`) é obrigatório para os avisos. O bit
`0x02` dos eventos é o que liga o aviso de actividade. Sem `POWER_MODES` o
firmware apaga por conta própria e não avisa. Com `POWER_MODES`, depois do
tipo `00` o host tem de passar os eventos a `02`, porque o firmware não
anuncia a tecla sozinho. B e C ficaram em power full: quem apaga é o host.

| | controle | eventos | comando |
|---|---|---|---|
| A | `01` | `06` | `openlogi diag rgb-events --control 01 --events 06 --seconds 90` |
| B | `03` | `06` | `openlogi diag rgb-events --control 03 --events 06 --seconds 90` |
| C | `03` | `04` | `openlogi diag rgb-events --control 03 --events 04 --seconds 90` |
| D | `01` | `04` | `openlogi diag rgb-events --control 01 --events 04 --seconds 90` |

`--device` escolhe pelo nome. `--color RRGGBB` pinta outra cor; sem ele, a
cor é vermelho. O agente tem de estar parado: o comando toma o lock dele.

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

Estado observado, sem números de série, com o host fora do controle: LED
Control gravado `True`, ao vivo `False` (o firmware é quem manda). Com o
host no controle, a premissa acima substitui esta: o firmware só notifica. Primary gravado e ao vivo: efeito 22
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

# Ao lado de lighting, não dentro. Não é o scale da cor.
# 65535 num timeout significa nunca. Omitir deixa o valor do teclado.
# hardware_brightness fica de fora neste aparelho: o 0x8040 não é transient
# e a função 2 gravaria o valor. Não há escrita volátil, por isso o --set
# é recusado.
[devices.<chave>]
idle_timeout_s = 60
sleep_timeout_s = 300
```

`brightness` escala a cor no host (`lighting_rgb`). `hardware_brightness` é
o `0x8040` e não entra nesse scale. Os dois timeouts são a config ao vivo
do `0x8071`: a escrita devolve as flags lidas e não chama `set_nv_config`.
Não há chave `persist` neste schema. Primary sem seção de zona usa o bloco
de cima. Logo sem seção acompanha o Primary se o efeito existir na lista
dele; senão fica quieto. `effect_period_ms` de um ripple fora de 2..=200 ms,
incluindo o 5000 partilhado com os outros efeitos, pede o período que o
teclado reporta.

### UI e CLI

UI: no cartão Lighting, um selector com os efeitos que **esse** cluster
listou, mais sliders dos parâmetros que `getEffectInfo` marcar. Logo só
aparece se o cluster 1 existir. «Light the keys» desligado continua a ser
`enabled = false` (onboard), não preto.

CLI: não entra no `openlogi api lighting` do `#2582`. Esse comando só lê e
grava `enabled` / cor / brilho. `openlogi diag lighting --effect` escreve o
efeito `0x8071` (ou `onboard`, que larga o controle). A cor é obrigatória
em `static`, `disabled`, `breathe` e `ripple`; `cycle`, `wave` e `onboard`
não a pedem. `--period-ms` de um ripple tem de estar entre 2 e 200; omitir
usa o período do teclado, não 5000. `openlogi diag brightness` lê o
`0x8040`. `--set` só escreve quando o aparelho marca o brilho como
transient; no G915 X (`0x03`) é recusado, para não gravar o valor. 
`openlogi diag rgb-power` lê e escreve os timeouts ao vivo.

### Como convive com os PRs do upstream

| PR | O que é | Relação |
|---|---|---|
| [#2023](https://github.com/AprilNEA/OpenLogi/pull/2023) | Respiração e ciclo em `0x8070`, volátil, por zona | Outro motor. O G915 X não tem `0x8070`. Não reutilizar ids nem offsets. Se os dois existirem no mesmo binário, o agente escolhe `0x8070` só quando o aparelho o tem (a ordem Auto de hoje) e `0x8071` quando não. |
| [#2751](https://github.com/AprilNEA/OpenLogi/pull/2751) | Com `0x8071` seguro, acordar e repintar depois do idle | Este fork toma `POWER_MODES`, pede o aviso de parado e faz a rampa e o apagar no host. O listener só existe enquanto o lease está activo. `enabled = false` não tem lease e não pinta. |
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
| Idle effect | `0x8071` função 8 no host, mais o aviso da função 1 | Tem. No tipo `00` o agente pede eventos `02`, faz a rampa volátil até 50% e, passado `max(sleep − idle, 0)`, manda a função 8 `01 03 00`. No tipo `01` manda `01 01 00` e repinta. Sem `set_nv_config` e sem escrever a função 7 | feito | baixo: RAM e power mode volátil |
| Idle timeout / Sleep timeout | `0x8071` `get/set_power_mode_config` | Tem, config ao vivo. `set_rgb_power_timeouts_on` lê as flags e escreve só os dois segundos. Sem `set_nv_config` | feito | baixo: RAM. No G915 X lido em 08/12: 60 s e 300 s, flags 0 |
| Luz por tecla | `0x8081` | Parcial: cor única em todas as zonas. `PerKeyV2Target::paint` em `write/lighting.rs` | grande (mapa de teclas + UI) | médio: exige o lease `0x8071`, senão o firmware tapa o quadro. Não gravar o quadro |
| Brilho de hardware (lido: 25 ao vivo) | `0x8040` | Leitura sim. Escrita só se `TRANSIENT` estiver no byte de capabilities. No G915 X (`0x03`) `set_hardware_brightness_on` recusa e não chama a função 2 | feito para ler; escrita bloqueada neste aparelho | baixo: não grava. Não há caminho volátil na função 2 |
| Bateria 36%, a descarregar | `0x1004` v5 | Tem leitura. `read_battery` em `crates/openlogi-device/src/inventory/features.rs` | feito | baixo: só leitura |
| Report rate 8 ms | não está na tabela de 35 features (`0x8060`/`0x8061` ausentes) | O agente sabe report rate para quem tem `0x8060`/`0x8061` (`set_report_rate_on`). Neste teclado a capability fica falsa | nenhum até uma leitura mostrar a feature | não escrever `0x8061` num aparelho que não a tem |
| Perfis onboard | `0x8101` v0 | Não tem. O agente modela `0x8100` (`get_onboard` em `write/onboard.rs`), que este teclado não anuncia | grande | alto: escrever perfil é flash e pode substituir o mapa de teclas do firmware |
| Teclas G / M / macros | `0x8010` / `0x8020` / `0x8030` | O agente tem isto para outros teclados (`session/keyboard.rs`, `Capabilities::g_keys`). **Este** dump não lista as três features | nenhum neste aparelho | não activar o row de G-keys sem a feature |
| Remap / lista de controlos | `0x1b05` v1 e `0x1b10` v0 | Não tem wrapper. O registo conhece `0x1b04`, que este teclado não tem. Há um teste de chamada crua a `0x1b05` em `write/tests.rs` | grande | alto: `0x1b05` grava o mapa. `0x1b10` primeiro só se lê |
| Desactivar teclas | `0x4523` v1 | Não tem. O agente implementa `0x4521` (`DisableKeysFeature`) e `0x4522`. Nenhum dos dois está no dump | médio, feature nova | médio: é uma máscara de teclas, confirmar por leitura antes de escrever |
| Layout | `0x4540` v1 | Nome no registo (`KeyboardInternationalLayouts`), sem wrapper e sem UI. O layout de host do OpenLogi é `0x4531`, ausente aqui | médio, depois de ler | médio: pode gravar o layout de fábrica |
| Fn / modificadores Logi | `0x8051` v0. Não há `0x40a0`/`0x40a2`/`0x40a3` | Fn-lock do OpenLogi (`set_fn_lock_on`, `Capabilities::fn_lock`) não se aplica a este teclado. `0x8051` não está no registo | médio, depois de ler | médio até se saber se a escrita é volátil |
| Nome amigável | `0x0007` | Wrapper `DeviceFriendlyNameFeature`. O agente não o edita neste fluxo | pequeno se for só mostrar | baixo se for só leitura |
| Estado wireless / reconexão | `0x1d4b` | Tem. O inventário trata a notificação e `reapply_reconnected_on_next_refresh` reaplica o volátil, o brilho `0x8040` e os timeouts se estiverem no config. Com a luz desligada, a reaplicação não manda preto | feito para o evento | baixo |
| Reset | `0x1802` | Só o nome no registo | não fazer | alto: repõe o aparelho |
| DFU `0x00d0`, OOB `0x1805`, hidden `0x1e00` e as features `unknown:*` | várias | Não são configuração de usuário | não fazer | alto |
| Regras do Solaar («rules cannot access modifier keys in Wayland») | nenhuma feature; é o motor de regras do Solaar | Não tem, e não faz parte do HID++ deste teclado | fora de escopo | — |

## 3. Ordem de PRs

Cada um cabe numa revisão. Nenhum grava EEPROM salvo o que diz «gravar».

1. **Feito neste PR.** `lighting.enabled = false` larga o `0x8071` e não pinta preto, na hora e na reconexão. Leases de outros routes ficam.
2. **Leitura.** `openlogi diag` imprime clusters, `effect_id`, capabilities, sw control, power-mode config e brilho `0x8040`, sem `set*`. Confirma os parâmetros do Wave/Ripple no aparelho real.
3. **Feito.** Efeitos voláteis `0x8071`: schema da seção 1, CLI, escrita RAM, reaplicar na reconexão. Sem UI. `enabled = false` continua a largar o lease. Sem `0x8070`.
4. **Feito.** Com o host no controle, o agente faz o idle e o sleep. O claim pede `POWER_MODES` e o aviso de parado. A matriz A–D no topo é a prova: sem esse bit não há aviso, e depois do tipo `00` o host tem de pedir o aviso de actividade. A rampa é volátil. A função 7 só é lida.
5. **Feito como leitura.** Brilho `0x8040` separado do scale do host. O intervalo vem de `get_info`. Sem `set_nv_config`. Neste aparelho o byte de capabilities é `0x03` (brilho de hardware e eventos, sem transient). A função 2 não tem flag volátil, por isso `--set` fica bloqueado e o valor gravado não muda.
6. **Feito.** Timeouts de idle e sleep via `set_power_mode_config`, ao vivo, com as flags devolvidas como foram lidas. `0` é recusado; `65535` é nunca. `persist = true` continua fora: não há escrita NV.
7. **Quadro `0x8081` por tecla**, por baixo do lease, volátil. O efeito de zona e o quadro não se pisam: o efeito `static` é a base, como `apply_per_key` já faz para a cor única.
8. **`0x8101` só leitura** (perfil activo, lista). Escrita noutro PR, com o risco de flash no título.
9. **`0x1b10` leitura, depois `0x1b05`** se a leitura mostrar controlos que o usuário muda. Sem `0x1b04`.
10. **`0x4523`** depois de uma leitura da máscara. Não reutilizar a máscara do `0x4521`.
11. **`0x8051` e `0x4540`** só se a leitura mostrar um interruptor (Fn, layout). Até lá o painel de Fn-lock fica escondido, porque a capability actual é falsa.

Não há PR para DFU, reset, hidden features, LED bin, nem para teclas G/M neste aparelho.

## 4. Leituras de 08/12 no G915 X

Só leitura, sem erro HID++. Receptor Lightspeed `046d:c547`, WPID `40B6`.
Sem números de série.

| Chamada | Resposta | Leitura |
|---|---|---|
| `0x8071` índice 8, fn 0 `ff ff` | `ff 00 02 00 63 00 04 08 00 …` | 2 clusters |
| fn 0 `00 ff` | `00 00 00 01 06 00 …` | cluster 0, location `0x0001` Primary, 6 efeitos |
| fn 0 `01 ff` | `01 00 00 02 04 00 …` | cluster 1, location `0x0002` Logo, 4 efeitos |
| fn 5 `00` | `00 …` | o firmware tem o controle (bate certo com o onboard do teste) |
| fn 7 `00` | `00 00 00 00 3c 01 2c 00 …` | flags 0, idle `0x003c` = 60 s, sleep `0x012c` = 300 s |
| fn 8 `00` | `00 01 00 …` | modo `0x01`, Full RGB. Não é um efeito de cluster |
| `0x8040` índice 13, fn 0 | `00 64 05 03 00 …` | máximo 100, capabilities `0x03` (hardware + eventos, sem transient). O resto da resposta não veio no registo; o teste do parser trata o resto como zero (mínimo 0, passo 5). Quem escreve usa o `get_info` do aparelho |
| fn 1 | `00 19 00` | brilho ao vivo 25 |
| `0x8081` índice 9, fn 0 `00` | `00 00 ff ff ff …` | por tecla, fora deste PR |
| `0x4523` índice 11, fn 0 | `00 …` | fora deste PR |
| `0x8101` índice 14, fn 0 | `01 01 00 80 05 80 7f 7f 07 14 ff ff ff 20 03 07` | fora deste PR |
| `0x1b10` índice 10, fn 0 | `80 00 …` | fora deste PR |
| `0x8051` índice 16, fn 0 | `03 ff 03 00 …` | fora deste PR |
| `0x4540` índice 12, fn 0 | `01 00 …` | fora deste PR |

O teste no teclado, no mesmo dia, no SHA `c65e654` dos PRs #1 e #2: static,
disabled, breathe, cycle, wave com logo fixo, ripple a 50 ms e onboard
voltaram a funcionar. O onboard regressou ao efeito gravado sem ficar preto.

O M720 não respondeu ao dump de features. Fica registado. Não é deste trabalho.

## 5. Como se lê

A seção 4 é o resultado destas chamadas no G915 X. Falta o `getEffectInfo`
de cada efeito (o terceiro byte deixa de ser `ff`) e o dump do M720, que
não respondeu. Correr com o agente OpenLogi **parado**. Não atribuir
valores no Solaar (`solaar config chave = valor` escreve).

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
