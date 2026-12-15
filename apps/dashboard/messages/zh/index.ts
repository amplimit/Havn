import type { Dictionary } from "@/messages";
import common from "./common";
import errors from "./errors";
import sidebar from "./sidebar";
import skills from "./skills";
import tasks from "./tasks";
import home from "./home";
import agentsNew from "./agentsNew";
import agentChat from "./agentChat";
import agentSettings from "./agentSettings";
import agentMemory from "./agentMemory";
import agentSkills from "./agentSkills";
import agentWorkspace from "./agentWorkspace";
import credentials from "./credentials";
import login from "./login";
import media from "./media";
import models from "./models";
import requests from "./requests";
import settings from "./settings";
import usage from "./usage";
import teams from "./teams";
import team from "./team";
import widgets from "./widgets";

const zh = {
  common,
  errors,
  sidebar,
  skills,
  tasks,
  home,
  agentsNew,
  agentChat,
  agentSettings,
  agentMemory,
  agentSkills,
  agentWorkspace,
  credentials,
  login,
  media,
  models,
  requests,
  settings,
  usage,
  teams,
  team,
  widgets,
} as const satisfies Dictionary;

export default zh;
