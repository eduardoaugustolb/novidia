import { expect, test } from "bun:test";
import { createNotice } from "../dashboard/notice.js";

test("avisos temporários expiram sem apagar o progresso de operações", async () => {
  let message = "";
  const notice = createNotice(text => { message = text; }, 20);
  notice.show("URL copiada");
  expect(message).toBe("URL copiada");
  notice.pending("login", "Conclua o login");
  notice.pending("restart", "Reiniciando");
  notice.show("Configuração salva");
  await Bun.sleep(45);
  expect(message).toBe("Reiniciando");
  notice.clear("restart");
  expect(message).toBe("Conclua o login");
  notice.clear("login");
  expect(message).toBe("Configuração salva");
  await Bun.sleep(45);
  expect(message).toBe("");
});
