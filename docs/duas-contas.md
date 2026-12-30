# Live RubinOT 0.3.0 · Duas contas

## Windows

1. Execute o novo `LiveRubinot.exe`. Ele usa o instalador integrado do projeto e substitui a cópia instalada. A conta 1 reaproveita o login anterior se ele continuar válido.
2. Clique em **Adicionar segunda conta**. Use **Copiar link** e cole em outro perfil do navegador ou em uma janela privada. Confira o usuário Twitch antes de autorizar. Se repetir a primeira conta, a ferramenta recusa o segundo login e permite tentar de novo.
3. Confira o nome e o indicador **Chat conectado** em cada cartão. Quando houver várias lives elegíveis, clique no nome do canal para selecionar outra live. É possível escolher o mesmo canal nos dois cartões.
4. Feche a janela para deixar as contas em segundo plano. Clique no ícone perto do relógio para reabrir. **Sair** no cartão desconecta apenas aquela conta e apaga o login dela. **Sair** no menu do ícone encerra o aplicativo e mantém os logins salvos.
5. O app procura versão nova ao abrir e a cada 6 horas. Para atualizar na hora, clique em **Procurar atualização**. Se houver versão nova, ele baixa, reinicia sozinho e reabre a janela.

A lista reúne as lives com `!rubinot` no título do time RubinOT da Twitch e das 100 maiores da categoria Tibia, porque muitos streamers não estão no time. A seleção automática vai para `rubini`, canal com pontos em dobro no jogo, sempre que ele estiver ao vivo com `!rubinot` no título. Sem ele, vai para `paulynhatv`. Sem os dois, prioriza a maior audiência do time e usa as demais se ninguém do time estiver ao vivo. Uma live escolhida no cartão é mantida enquanto for elegível. Se terminar, o aplicativo procura outra. A escolha pelo cartão vale durante a sessão. Os logins sobrevivem ao reinício e os cronômetros começam do zero. O modo reforço legado continua restrito à conta 1.

Os tempos e as estimativas são individuais. O app acompanha o chat em segundo plano, sem exibir vídeo. Para verificar créditos, consulte a [Live Store do RubinOT](https://wiki.rubinot.com/pt-BR/live-store) e confira o vínculo e o personagem online de cada conta.

## Terminal e Docker

O modo terminal continua com uma conta por padrão. Defina `CONTAS=2` para usar as duas. No PowerShell, na pasta do executável, execute

```powershell
$env:CONTAS = "2"
.\LiveRubinot.exe --terminal
```

No Windows, encerre a instância da bandeja antes de abrir o terminal. No Docker, passe `-e CONTAS=2` e mantenha o volume montado em `/data`. Autorize um código por vez e confira a identificação da conta em cada solicitação.

| Variável | Efeito |
| --- | --- |
| `CANAL` | Fixa um canal para as duas contas. Sem a variável, a seleção é automática. |
| `CANAL_2` | Substitui o filtro apenas para a conta 2. Aceita o login do canal sem `#`. |
| `DATA_DIR` | Pasta de dados, com `token.dat` para a conta 1 e `token-2.dat` para a conta 2. |

Um canal fixo precisa estar ao vivo e ter `!rubinot` no título. Se não atender a esses critérios, o perfil aguarda. Os códigos de ativação aparecem na janela ou na saída do terminal, que pode ser capturada pelos logs do Docker. Não compartilhe esses códigos nem os arquivos de token.
